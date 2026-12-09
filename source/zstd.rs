//! Zstandard decompression, written from the format's specification (RFC 8878), to read
//! compressed `.blend` files. Dictionaries are not supported. Each frame's checksum is
//! checked when it has one.

use crate::bytes::{Error, Result};

const MAGIC: u32 = 0xFD2F_B528;
/// The largest block a frame may hold.
const BLOCK_MAX: usize = 128 * 1024;

const LITERAL_LENGTH_DEFAULT: [i16; 36] =
    [4, 3, 2, 2, 2, 2, 2, 2, 2, 2, 2, 2, 2, 1, 1, 1, 2, 2, 2, 2, 2, 2, 2, 2, 2, 3, 2, 1, 1, 1, 1, 1, -1, -1, -1, -1];
const MATCH_LENGTH_DEFAULT: [i16; 53] = [
    1, 4, 3, 2, 2, 2, 2, 2, 2, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, -1, -1, -1,
    -1, -1, -1, -1,
];
const OFFSET_DEFAULT: [i16; 29] = [1, 1, 1, 1, 1, 1, 2, 2, 2, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, -1, -1, -1, -1, -1];

/// For each literal length code: the smallest length it stands for and how many more
/// bits follow.
const LITERAL_LENGTH_BASE: [(u32, u32); 36] = [
    (0, 0), (1, 0), (2, 0), (3, 0), (4, 0), (5, 0), (6, 0), (7, 0), (8, 0), (9, 0), (10, 0), (11, 0), (12, 0), (13, 0), (14, 0), (15, 0),
    (16, 1), (18, 1), (20, 1), (22, 1), (24, 2), (28, 2), (32, 3), (40, 3), (48, 4), (64, 6), (128, 7), (256, 8), (512, 9), (1024, 10),
    (2048, 11), (4096, 12), (8192, 13), (16384, 14), (32768, 15), (65536, 16),
];
const MATCH_LENGTH_BASE: [(u32, u32); 53] = [
    (3, 0), (4, 0), (5, 0), (6, 0), (7, 0), (8, 0), (9, 0), (10, 0), (11, 0), (12, 0), (13, 0), (14, 0), (15, 0), (16, 0), (17, 0), (18, 0),
    (19, 0), (20, 0), (21, 0), (22, 0), (23, 0), (24, 0), (25, 0), (26, 0), (27, 0), (28, 0), (29, 0), (30, 0), (31, 0), (32, 0), (33, 0),
    (34, 0), (35, 1), (37, 1), (39, 1), (41, 1), (43, 2), (47, 2), (51, 3), (59, 3), (67, 4), (83, 4), (99, 5), (131, 7), (259, 8), (515, 9),
    (1027, 10), (2051, 11), (4099, 12), (8195, 13), (16387, 14), (32771, 15), (65539, 16),
];

fn fail<T>(at: usize, message: &str) -> Result<T> {
    Err(Error::new(at, format!("compressed data: {message}")))
}

/// The position of the highest set bit; the value must not be zero.
fn top_bit(v: u32) -> u32 {
    31 - v.leading_zeros()
}

/// Bits read from the first byte on, lowest bit first.
struct Forward<'a> {
    data: &'a [u8],
    /// In bits.
    at: usize,
}

impl Forward<'_> {
    fn bits(&mut self, count: u32) -> Result<u32> {
        let mut out = 0u32;
        for i in 0..count {
            let byte = self.data.get(self.at / 8).ok_or_else(|| Error::new(self.at / 8, "compressed data: a table description ends early"))?;
            out |= ((byte >> (self.at % 8)) as u32 & 1) << i;
            self.at += 1;
        }
        Ok(out)
    }

    /// How many whole bytes have been touched.
    fn bytes_used(&self) -> usize {
        self.at.div_ceil(8)
    }
}

/// Bits read from the last byte back to the first. The highest set bit of the last byte
/// marks where the data starts. Reading past the first byte gives zeros and is counted, so
/// the caller can tell.
struct Backward<'a> {
    data: &'a [u8],
    /// How many bits are left; negative once more were asked for than there are.
    left: i64,
}

impl<'a> Backward<'a> {
    fn new(data: &'a [u8], at: usize) -> Result<Self> {
        match data.last() {
            Some(&last) if last != 0 => Ok(Self { data, left: (data.len() as i64 - 1) * 8 + top_bit(last as u32) as i64 }),
            _ => fail(at, "a bit stream has no end mark"),
        }
    }

    /// The `count` bits at and after bit `from`, with zeros for bits before the start.
    fn window(&self, from: i64, count: u32) -> u64 {
        if count == 0 {
            return 0;
        }
        let (start, have, missing) = if from < 0 { (0, count as i64 + from, (-from) as u32) } else { (from, count as i64, 0) };
        if have <= 0 {
            return 0;
        }
        let byte = (start / 8) as usize;
        let mut word = 0u64;
        for (i, b) in self.data[byte.min(self.data.len())..].iter().take(8).enumerate() {
            word |= (*b as u64) << (8 * i);
        }
        ((word >> (start % 8)) & ((1u64 << have) - 1)) << missing
    }

    /// The next `count` bits (at most 56), the first one read being the highest.
    fn bits(&mut self, count: u32) -> u64 {
        self.left -= count as i64;
        self.window(self.left, count)
    }

    fn peek(&self, count: u32) -> u64 {
        self.window(self.left - count as i64, count)
    }
}

/// A decoding table for one of the entropy codes: for each state, the symbol it gives, and
/// the next state as a base plus some bits read.
#[derive(Clone, Default)]
struct Table {
    symbol: Vec<u8>,
    bits: Vec<u8>,
    base: Vec<u16>,
    log: u32,
}

impl Table {
    /// Build from how often each symbol occurs out of `1 << log`; -1 means "less than once".
    fn build(counts: &[i16], log: u32, at: usize) -> Result<Table> {
        let size = 1usize << log;
        let mut symbol = vec![0u8; size];
        let mut next = vec![0u32; counts.len()];
        let mut high = size;
        for (s, &count) in counts.iter().enumerate() {
            if count == -1 {
                if high == 0 {
                    return fail(at, "a code table is overfull");
                }
                high -= 1;
                symbol[high] = s as u8;
                next[s] = 1;
            } else {
                next[s] = count as u32;
            }
        }
        let step = (size >> 1) + (size >> 3) + 3;
        let mut place = 0;
        for (s, &count) in counts.iter().enumerate() {
            for _ in 0..count.max(0) {
                symbol[place] = s as u8;
                place = (place + step) & (size - 1);
                while place >= high {
                    place = (place + step) & (size - 1);
                }
            }
        }
        if place != 0 {
            return fail(at, "a code table does not fill its states");
        }
        let (mut bits, mut base) = (vec![0u8; size], vec![0u16; size]);
        for state in 0..size {
            let s = symbol[state] as usize;
            let x = next[s];
            next[s] += 1;
            if x == 0 {
                return fail(at, "a code table uses a symbol that never occurs");
            }
            bits[state] = (log - top_bit(x)) as u8;
            base[state] = ((x << bits[state]) as usize - size) as u16;
        }
        Ok(Table { symbol, bits, base, log })
    }

    /// A table that always gives one symbol.
    fn single(symbol: u8) -> Table {
        Table { symbol: vec![symbol], bits: vec![0], base: vec![0], log: 0 }
    }

    /// Read a table's description: its size, then each symbol's share. Returns the table
    /// and how many bytes the description took.
    fn read(data: &[u8], max_log: u32, max_symbol: usize, at: usize) -> Result<(Table, usize)> {
        let mut r = Forward { data, at: 0 };
        let log = 5 + r.bits(4)?;
        if log > max_log {
            return fail(at, "a code table is larger than allowed");
        }
        let mut remaining: i32 = 1 << log;
        let mut counts: Vec<i16> = Vec::new();
        while remaining > 0 {
            if counts.len() > max_symbol {
                return fail(at, "a code table has too many symbols");
            }
            // A value takes fewer bits when it is small enough to tell apart without the
            // top one.
            let bits = top_bit(remaining as u32 + 1) + 1;
            let mut value = r.bits(bits)? as i32;
            let low_mask = (1 << (bits - 1)) - 1;
            let threshold = (1 << bits) - 1 - (remaining + 1);
            if (value & low_mask) < threshold {
                r.at -= 1;
                value &= low_mask;
            } else if value > low_mask {
                value -= threshold;
            }
            let count = value - 1;
            remaining -= count.abs();
            counts.push(count as i16);
            if count == 0 {
                // Runs of symbols that never occur are counted two bits at a time.
                loop {
                    let run = r.bits(2)?;
                    for _ in 0..run {
                        counts.push(0);
                    }
                    if run != 3 {
                        break;
                    }
                }
            }
        }
        if remaining != 0 || counts.len() > max_symbol + 1 {
            return fail(at, "a code table's shares do not add up");
        }
        Ok((Table::build(&counts, log, at)?, r.bytes_used()))
    }
}

/// The prefix code for literal bytes: for each run of `max_bits` bits, the byte it starts
/// with and how many of the bits that byte used.
#[derive(Clone, Default)]
struct Prefix {
    symbol: Vec<u8>,
    used: Vec<u8>,
    max_bits: u32,
}

impl Prefix {
    /// Read the code's description; returns the code and the bytes the description took.
    fn read(data: &[u8], at: usize) -> Result<(Prefix, usize)> {
        let Some(&header) = data.first() else { return fail(at, "a literals code is missing") };
        let mut weights: Vec<u8> = Vec::new();
        let taken;
        if header >= 128 {
            // Weights stored as they are, four bits each.
            let count = header as usize - 127;
            taken = 1 + count.div_ceil(2);
            let Some(body) = data.get(1..taken) else { return fail(at, "a literals code ends early") };
            for i in 0..count {
                weights.push(if i % 2 == 0 { body[i / 2] >> 4 } else { body[i / 2] & 15 });
            }
        } else {
            // Weights compressed with a table and two states taking turns.
            taken = 1 + header as usize;
            let Some(body) = data.get(1..taken) else { return fail(at, "a literals code ends early") };
            let (table, used) = Table::read(body, 6, 255, at)?;
            let mut stream = Backward::new(&body[used.min(body.len())..], at)?;
            let mut a = stream.bits(table.log) as usize;
            let mut b = stream.bits(table.log) as usize;
            loop {
                if weights.len() > 255 {
                    return fail(at, "a literals code has too many weights");
                }
                weights.push(table.symbol[a]);
                a = table.base[a] as usize + stream.bits(table.bits[a] as u32) as usize;
                if stream.left < 0 {
                    weights.push(table.symbol[b]);
                    break;
                }
                weights.push(table.symbol[b]);
                b = table.base[b] as usize + stream.bits(table.bits[b] as u32) as usize;
                if stream.left < 0 {
                    weights.push(table.symbol[a]);
                    break;
                }
            }
        }
        // The last symbol's weight is whatever fills the code up to a power of two.
        let mut total = 0u32;
        for &w in &weights {
            if w > 11 {
                return fail(at, "a literals code has a weight too large");
            }
            if w > 0 {
                total += 1 << (w - 1);
            }
        }
        if total == 0 {
            return fail(at, "a literals code has no weights");
        }
        let max_bits = top_bit(total) + 1;
        let rest = (1u32 << max_bits) - total;
        if !rest.is_power_of_two() || max_bits > 11 || weights.len() > 255 {
            return fail(at, "a literals code does not fill its range");
        }
        weights.push(top_bit(rest) as u8 + 1);
        // Symbols with smaller weights (longer codes) come first, each weight in symbol order.
        let size = 1usize << max_bits;
        let (mut symbol, mut used) = (vec![0u8; size], vec![0u8; size]);
        let mut place = 0;
        for weight in 1..=max_bits {
            for (s, &w) in weights.iter().enumerate() {
                if w as u32 == weight {
                    let span = 1usize << (weight - 1);
                    for slot in place..place + span {
                        symbol[slot] = s as u8;
                        used[slot] = (max_bits + 1 - weight) as u8;
                    }
                    place += span;
                }
            }
        }
        Ok((Prefix { symbol, used, max_bits }, taken))
    }

    /// Decode one stream into exactly `out.len()` bytes.
    fn decode(&self, data: &[u8], out: &mut [u8], at: usize) -> Result<()> {
        let mut stream = Backward::new(data, at)?;
        for slot in out.iter_mut() {
            let state = stream.peek(self.max_bits) as usize;
            *slot = self.symbol[state];
            stream.left -= self.used[state] as i64;
        }
        if stream.left != 0 {
            return fail(at, "a literals stream does not end where it should");
        }
        Ok(())
    }
}

/// What carries over from one block of a frame to the next.
struct Frame {
    prefix: Option<Prefix>,
    literal_lengths: Option<Table>,
    offsets: Option<Table>,
    match_lengths: Option<Table>,
    /// The last three offsets used, newest first.
    recent: [usize; 3],
    /// Where this frame's output starts.
    start: usize,
}

fn literals<'a>(data: &'a [u8], frame: &mut Frame, at: usize) -> Result<(Vec<u8>, &'a [u8])> {
    let Some(&first) = data.first() else { return fail(at, "a block has no literals section") };
    let (kind, format) = (first & 3, (first >> 2) & 3);
    let field = |bytes: usize| -> Result<u64> {
        let Some(raw) = data.get(..bytes) else { return fail(at, "a literals header ends early") };
        Ok(raw.iter().enumerate().fold(0u64, |v, (i, b)| v | (*b as u64) << (8 * i)))
    };
    if kind < 2 {
        let (size, header) = match format {
            0 | 2 => ((first >> 3) as usize, 1),
            1 => ((field(2)? >> 4) as usize, 2),
            _ => ((field(3)? >> 4) as usize, 3),
        };
        if size > BLOCK_MAX {
            return fail(at, "a block's literals are too long");
        }
        return if kind == 0 {
            let Some(raw) = data.get(header..header + size) else { return fail(at, "a block's literals end early") };
            Ok((raw.to_vec(), &data[header + size..]))
        } else {
            let Some(&byte) = data.get(header) else { return fail(at, "a block's literals end early") };
            Ok((vec![byte; size], &data[header + 1..]))
        };
    }
    let (header, size_bits, streams) = match format {
        0 => (3, 10, 1),
        1 => (3, 10, 4),
        2 => (4, 14, 4),
        _ => (5, 18, 4),
    };
    let value = field(header)? >> 4;
    let size = (value & ((1 << size_bits) - 1)) as usize;
    let packed = (value >> size_bits) as usize;
    if size > BLOCK_MAX {
        return fail(at, "a block's literals are too long");
    }
    let Some(mut body) = data.get(header..header + packed) else { return fail(at, "a block's literals end early") };
    let rest = &data[header + packed..];
    if kind == 2 {
        let (prefix, used) = Prefix::read(body, at)?;
        frame.prefix = Some(prefix);
        body = &body[used..];
    }
    let Some(prefix) = &frame.prefix else { return fail(at, "a block reuses a literals code that was never given") };
    let mut out = vec![0u8; size];
    if streams == 1 {
        prefix.decode(body, &mut out, at)?;
    } else {
        // Four streams: the sizes of the first three, then the streams back to back.
        if body.len() < 6 {
            return fail(at, "a block's literal streams end early");
        }
        let sizes: Vec<usize> = (0..3).map(|i| u16::from_le_bytes([body[i * 2], body[i * 2 + 1]]) as usize).collect();
        let each = size.div_ceil(4);
        let (mut from, mut done) = (6, 0);
        for i in 0..4 {
            let length = if i < 3 { sizes[i] } else { body.len().saturating_sub(from) };
            let Some(stream) = body.get(from..from + length) else { return fail(at, "a block's literal streams end early") };
            let count = if i < 3 { each.min(size - done) } else { size - done };
            prefix.decode(stream, &mut out[done..done + count], at)?;
            from += length;
            done += count;
        }
    }
    Ok((out, rest))
}

/// One of the three sequence code tables, as its mode in the block says to get it.
fn sequence_table<'a>(
    mode: u8,
    data: &'a [u8],
    kept: &mut Option<Table>,
    default: (&[i16], u32),
    max_log: u32,
    max_symbol: usize,
    at: usize,
) -> Result<&'a [u8]> {
    match mode {
        0 => {
            *kept = Some(Table::build(default.0, default.1, at)?);
            Ok(data)
        }
        1 => {
            let Some(&symbol) = data.first() else { return fail(at, "a sequence table ends early") };
            if symbol as usize > max_symbol {
                return fail(at, "a sequence table names a code that does not exist");
            }
            *kept = Some(Table::single(symbol));
            Ok(&data[1..])
        }
        2 => {
            let (table, used) = Table::read(data, max_log, max_symbol, at)?;
            *kept = Some(table);
            Ok(&data[used.min(data.len())..])
        }
        _ if kept.is_some() => Ok(data),
        _ => fail(at, "a block reuses a sequence table that was never given"),
    }
}

/// Decode one compressed block onto the end of `out`.
fn block(data: &[u8], frame: &mut Frame, out: &mut Vec<u8>, at: usize) -> Result<()> {
    let (literals, rest) = literals(data, frame, at)?;
    let Some(&first) = rest.first() else {
        out.extend_from_slice(&literals);
        return Ok(());
    };
    let (count, header) = match first {
        0 => (0, 1),
        1..=127 => (first as usize, 1),
        128..=254 => match rest.get(1) {
            Some(&b) => (((first as usize - 128) << 8) + b as usize, 2),
            None => return fail(at, "a sequence count ends early"),
        },
        _ => match rest.get(1..3) {
            Some(b) => (b[0] as usize + ((b[1] as usize) << 8) + 0x7F00, 3),
            None => return fail(at, "a sequence count ends early"),
        },
    };
    if count == 0 {
        out.extend_from_slice(&literals);
        return Ok(());
    }
    let Some(&modes) = rest.get(header) else { return fail(at, "a sequences header ends early") };
    let mut body = &rest[header + 1..];
    body = sequence_table(modes >> 6, body, &mut frame.literal_lengths, (&LITERAL_LENGTH_DEFAULT, 6), 9, 35, at)?;
    body = sequence_table((modes >> 4) & 3, body, &mut frame.offsets, (&OFFSET_DEFAULT, 5), 8, 31, at)?;
    body = sequence_table((modes >> 2) & 3, body, &mut frame.match_lengths, (&MATCH_LENGTH_DEFAULT, 6), 9, 52, at)?;
    let (ll, of, ml) = match (&frame.literal_lengths, &frame.offsets, &frame.match_lengths) {
        (Some(ll), Some(of), Some(ml)) => (ll, of, ml),
        _ => return fail(at, "a sequence table is missing"),
    };
    let mut stream = Backward::new(body, at)?;
    let mut ll_state = stream.bits(ll.log) as usize;
    let mut of_state = stream.bits(of.log) as usize;
    let mut ml_state = stream.bits(ml.log) as usize;
    let mut used = 0;
    for n in 0..count {
        let of_code = of.symbol[of_state] as u32;
        let (ml_base, ml_bits) = MATCH_LENGTH_BASE[ml.symbol[ml_state] as usize];
        let (ll_base, ll_bits) = LITERAL_LENGTH_BASE[ll.symbol[ll_state] as usize];
        if of_code > 31 {
            return fail(at, "an offset code is out of range");
        }
        let raw = (1u64 << of_code) + stream.bits(of_code);
        let length = ml_base as usize + stream.bits(ml_bits) as usize;
        let run = ll_base as usize + stream.bits(ll_bits) as usize;
        if n + 1 < count {
            ll_state = ll.base[ll_state] as usize + stream.bits(ll.bits[ll_state] as u32) as usize;
            ml_state = ml.base[ml_state] as usize + stream.bits(ml.bits[ml_state] as u32) as usize;
            of_state = of.base[of_state] as usize + stream.bits(of.bits[of_state] as u32) as usize;
        }
        if stream.left < 0 {
            return fail(at, "the sequences run past their data");
        }
        // Small values name one of the last three offsets; with no literals before the
        // match they shift by one, and the fourth choice is the newest offset less one.
        let recent = &mut frame.recent;
        let offset = if raw > 3 {
            let offset = (raw - 3) as usize;
            *recent = [offset, recent[0], recent[1]];
            offset
        } else {
            match raw as usize + (run == 0) as usize {
                1 => recent[0],
                2 => {
                    *recent = [recent[1], recent[0], recent[2]];
                    recent[0]
                }
                3 => {
                    *recent = [recent[2], recent[0], recent[1]];
                    recent[0]
                }
                _ => {
                    let offset = recent[0].wrapping_sub(1);
                    if offset == 0 || offset == usize::MAX {
                        return fail(at, "a repeated offset is zero");
                    }
                    *recent = [offset, recent[0], recent[1]];
                    offset
                }
            }
        };
        let Some(run_bytes) = literals.get(used..used + run) else { return fail(at, "the sequences use more literals than there are") };
        out.extend_from_slice(run_bytes);
        used += run;
        if offset == 0 || offset > out.len() - frame.start {
            return fail(at, "a match reaches before the start of the data");
        }
        let from = out.len() - offset;
        if offset >= length {
            out.extend_from_within(from..from + length);
        } else {
            // The match overlaps what it writes: a repeating pattern.
            for i in 0..length {
                let byte = out[from + i];
                out.push(byte);
            }
        }
    }
    if stream.left != 0 {
        return fail(at, "the sequences do not end where their data does");
    }
    out.extend_from_slice(&literals[used..]);
    Ok(())
}

/// The 64-bit XXH hash with seed 0, which frames use as their checksum.
pub fn xxh64(data: &[u8]) -> u64 {
    const P1: u64 = 0x9E37_79B1_85EB_CA87;
    const P2: u64 = 0xC2B2_AE3D_27D4_EB4F;
    const P3: u64 = 0x1656_67B1_9E37_79F9;
    const P4: u64 = 0x85EB_CA77_C2B2_AE63;
    const P5: u64 = 0x27D4_EB2F_1656_67C5;
    let word = |b: &[u8]| u64::from_le_bytes([b[0], b[1], b[2], b[3], b[4], b[5], b[6], b[7]]);
    let round = |acc: u64, input: u64| acc.wrapping_add(input.wrapping_mul(P2)).rotate_left(31).wrapping_mul(P1);
    let mut rest = data;
    let mut hash = if data.len() >= 32 {
        let mut v = [P1.wrapping_add(P2), P2, 0, 0u64.wrapping_sub(P1)];
        while rest.len() >= 32 {
            for (i, lane) in v.iter_mut().enumerate() {
                *lane = round(*lane, word(&rest[i * 8..]));
            }
            rest = &rest[32..];
        }
        let mut h = v[0].rotate_left(1).wrapping_add(v[1].rotate_left(7)).wrapping_add(v[2].rotate_left(12)).wrapping_add(v[3].rotate_left(18));
        for lane in v {
            h = (h ^ round(0, lane)).wrapping_mul(P1).wrapping_add(P4);
        }
        h
    } else {
        P5
    };
    hash = hash.wrapping_add(data.len() as u64);
    while rest.len() >= 8 {
        hash = (hash ^ round(0, word(rest))).rotate_left(27).wrapping_mul(P1).wrapping_add(P4);
        rest = &rest[8..];
    }
    if rest.len() >= 4 {
        let v = u32::from_le_bytes([rest[0], rest[1], rest[2], rest[3]]) as u64;
        hash = (hash ^ v.wrapping_mul(P1)).rotate_left(23).wrapping_mul(P2).wrapping_add(P3);
        rest = &rest[4..];
    }
    for &b in rest {
        hash = (hash ^ (b as u64).wrapping_mul(P5)).rotate_left(11).wrapping_mul(P1);
    }
    hash ^= hash >> 33;
    hash = hash.wrapping_mul(P2);
    hash ^= hash >> 29;
    hash = hash.wrapping_mul(P3);
    hash ^ (hash >> 32)
}

/// Whether data starts like a Zstandard file.
pub fn is_compressed(data: &[u8]) -> bool {
    data.len() >= 4 && u32::from_le_bytes([data[0], data[1], data[2], data[3]]) == MAGIC
}

/// Decompress every frame in `data`, one after another. Fails rather than produce more
/// than `limit` bytes.
pub fn decompress(data: &[u8], limit: usize) -> Result<Vec<u8>> {
    let mut out = Vec::new();
    let mut at = 0;
    let take = |at: usize, count: usize| data.get(at..at + count).ok_or_else(|| Error::new(at, "compressed data: the file ends early"));
    let number = |at: usize, count: usize| -> Result<u64> { Ok(take(at, count)?.iter().enumerate().fold(0u64, |v, (i, b)| v | (*b as u64) << (8 * i))) };
    while at < data.len() {
        let magic = number(at, 4)? as u32;
        if magic & 0xFFFF_FFF0 == 0x184D_2A50 {
            // A frame to skip: a size, then that many bytes of something else.
            at += 8 + number(at + 4, 4)? as usize;
            continue;
        }
        if magic != MAGIC {
            return fail(at, "a frame does not start with the format's mark");
        }
        let descriptor = take(at + 4, 1)?[0];
        at += 5;
        let single = descriptor & 0x20 != 0;
        if descriptor & 0x08 != 0 {
            return fail(at, "a frame uses a reserved bit");
        }
        if !single {
            at += 1;
        }
        let dictionary = [0, 1, 2, 4][(descriptor & 3) as usize];
        if dictionary > 0 && number(at, dictionary)? != 0 {
            return fail(at, "a frame needs a dictionary, which is not supported");
        }
        at += dictionary;
        let size_bytes = match descriptor >> 6 {
            0 => single as usize,
            1 => 2,
            2 => 4,
            _ => 8,
        };
        let stated = if size_bytes > 0 { Some(number(at, size_bytes)? + if size_bytes == 2 { 256 } else { 0 }) } else { None };
        at += size_bytes;
        let mut frame = Frame { prefix: None, literal_lengths: None, offsets: None, match_lengths: None, recent: [1, 4, 8], start: out.len() };
        loop {
            let header = number(at, 3)? as usize;
            at += 3;
            let (last, kind, size) = (header & 1 != 0, (header >> 1) & 3, header >> 3);
            match kind {
                0 => {
                    out.extend_from_slice(take(at, size)?);
                    at += size;
                }
                1 => {
                    let byte = take(at, 1)?[0];
                    out.resize(out.len() + size, byte);
                    at += 1;
                }
                2 => {
                    if size > BLOCK_MAX {
                        return fail(at, "a block is larger than allowed");
                    }
                    block(take(at, size)?, &mut frame, &mut out, at)?;
                    at += size;
                }
                _ => return fail(at, "a block has a reserved kind"),
            }
            if out.len() > limit {
                return fail(at, "the data is larger than allowed");
            }
            if last {
                break;
            }
        }
        let content = &out[frame.start..];
        if stated.is_some_and(|s| s != content.len() as u64) {
            return fail(at, "a frame's size does not match what it says");
        }
        if descriptor & 0x04 != 0 {
            if number(at, 4)? as u32 != xxh64(content) as u32 {
                return fail(at, "a frame's checksum does not match its content");
            }
            at += 4;
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_checksum_matches_known_values() {
        assert_eq!(xxh64(b""), 0xEF46_DB37_51D8_E999);
        assert_eq!(xxh64(b"a"), 0xD24E_C4F1_A98C_6E5B);
        assert_eq!(xxh64(b"abc"), 0x44BC_2CF5_AD77_0999);
    }

    #[test]
    fn stored_and_repeated_blocks_come_back() {
        // One frame: a stored block of five bytes, then a repeated byte, with a size.
        let mut data = vec![0x28, 0xB5, 0x2F, 0xFD, 0x20, 9];
        data.extend_from_slice(&[5 << 3, 0, 0]);
        data.extend_from_slice(b"hello");
        data.extend_from_slice(&[(4 << 3) | 2 | 1, 0, 0, b'!']);
        assert!(is_compressed(&data));
        assert_eq!(decompress(&data, 100).unwrap(), b"hello!!!!");
        assert!(decompress(&data, 8).is_err());
        // A frame to skip in front changes nothing.
        let mut skipped = vec![0x50, 0x2A, 0x4D, 0x18, 3, 0, 0, 0, 1, 2, 3];
        skipped.extend_from_slice(&data);
        assert_eq!(decompress(&skipped, 100).unwrap(), b"hello!!!!");
        // A wrong size, a cut file and a wrong mark are refused.
        let mut wrong = data.clone();
        wrong[5] = 8;
        assert!(decompress(&wrong, 100).is_err());
        assert!(decompress(&data[..data.len() - 2], 100).is_err());
        assert!(decompress(b"plain text", 100).is_err());
    }

    #[test]
    fn a_compressed_block_of_literals_and_one_match_comes_back() {
        // Literals "abc" stored raw; one sequence with the default tables: 3 literals,
        // then a match of 3 bytes 3 back. The default tables' first states give literal
        // length code 0... so the codes are picked through the states read at the start.
        // Offset value 6 = (1 << 2) + 2 means offset 3: code 2, extra bits 10.
        let ll = Table::build(&LITERAL_LENGTH_DEFAULT, 6, 0).unwrap();
        let of = Table::build(&OFFSET_DEFAULT, 5, 0).unwrap();
        let ml = Table::build(&MATCH_LENGTH_DEFAULT, 6, 0).unwrap();
        let ll_state = ll.symbol.iter().position(|&s| s == 3).unwrap() as u64;
        let of_state = of.symbol.iter().position(|&s| s == 2).unwrap() as u64;
        let ml_state = ml.symbol.iter().position(|&s| s == 0).unwrap() as u64;
        // The stream is read from its end: states (6, 5 and 6 bits), then the offset's two
        // extra bits. Written here first-read-first, then packed back to front.
        let fields: [(u64, u32); 4] = [(ll_state, 6), (of_state, 5), (ml_state, 6), (0b10, 2)];
        let total: u32 = fields.iter().map(|f| f.1).sum();
        let mut value = 1u64;
        for (v, bits) in fields {
            value = (value << bits) | v;
        }
        let stream: Vec<u8> = value.to_le_bytes()[..(total as usize + 1).div_ceil(8)].to_vec();
        let mut body = vec![3 << 3, b'a', b'b', b'c', 1, 0];
        body.extend_from_slice(&stream);
        let mut data = vec![0x28, 0xB5, 0x2F, 0xFD, 0x20, 6];
        data.extend_from_slice(&[((body.len() as u8) << 3) | 4 | 1, 0, 0]);
        data.extend_from_slice(&body);
        assert_eq!(decompress(&data, 100).unwrap(), b"abcabc");
    }
}
