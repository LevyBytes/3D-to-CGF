//! Decoding BC7 texture blocks: 16 bytes for 4 by 4 pixels of colour and alpha, in one of
//! eight modes. Written from the format's description (the BPTC texture compression
//! specification, also in Microsoft's Direct3D 11 format documentation).

/// What one mode holds: subsets, partition bits, rotation bits, index selection bits,
/// colour bits, alpha bits, a bit per endpoint, a bit per subset, index bits, second
/// index bits.
const MODES: [[u8; 10]; 8] = [
    [3, 4, 0, 0, 4, 0, 1, 0, 3, 0],
    [2, 6, 0, 0, 6, 0, 0, 1, 3, 0],
    [3, 6, 0, 0, 5, 0, 0, 0, 2, 0],
    [2, 6, 0, 0, 7, 0, 1, 0, 2, 0],
    [1, 0, 2, 1, 5, 6, 0, 0, 2, 3],
    [1, 0, 2, 0, 7, 8, 0, 0, 2, 2],
    [1, 0, 0, 0, 7, 7, 1, 0, 4, 0],
    [2, 6, 0, 0, 5, 5, 1, 0, 2, 0],
];

/// Which of two subsets each pixel belongs to, one bit a pixel from the first pixel up,
/// for each of the 64 partitions.
const TWO: [u16; 64] = [
    0xCCCC, 0x8888, 0xEEEE, 0xECC8, 0xC880, 0xFEEC, 0xFEC8, 0xEC80, 0xC800, 0xFFEC, 0xFE80, 0xE800, 0xFFE8, 0xFF00, 0xFFF0, 0xF000, 0xF710, 0x008E,
    0x7100, 0x08CE, 0x008C, 0x7310, 0x3100, 0x8CCE, 0x088C, 0x3110, 0x6666, 0x366C, 0x17E8, 0x0FF0, 0x718E, 0x399C, 0xAAAA, 0xF0F0, 0x5A5A, 0x33CC,
    0x3C3C, 0x55AA, 0x9696, 0xA55A, 0x73CE, 0x13C8, 0x324C, 0x3BDC, 0x6996, 0xC33C, 0x9966, 0x0660, 0x0272, 0x04E4, 0x4E40, 0x2720, 0xC936, 0x936C,
    0x39C6, 0x639C, 0x9336, 0x9CC6, 0x817E, 0xE718, 0xCCF0, 0x0FCC, 0x7744, 0xEE22,
];

/// Which of three subsets each pixel belongs to, two bits a pixel from the first pixel up.
const THREE: [u32; 64] = [
    0xAA685050, 0x6A5A5040, 0x5A5A4200, 0x5450A0A8, 0xA5A50000, 0xA0A05050, 0x5555A0A0, 0x5A5A5050, 0xAA550000, 0xAA555500, 0xAAAA5500, 0x90909090,
    0x94949494, 0xA4A4A4A4, 0xA9A59450, 0x2A0A4250, 0xA5945040, 0x0A425054, 0xA5A5A500, 0x55A0A0A0, 0xA8A85454, 0x6A6A4040, 0xA4A45000, 0x1A1A0500,
    0x0050A4A4, 0xAAA59090, 0x14696914, 0x69691400, 0xA08585A0, 0xAA821414, 0x50A4A450, 0x6A5A0200, 0xA9A58000, 0x5090A0A8, 0xA8A09050, 0x24242424,
    0x00AA5500, 0x24924924, 0x24499224, 0x50A50A50, 0x500AA550, 0xAAAA4444, 0x66660000, 0xA5A0A5A0, 0x50A050A0, 0x69286928, 0x44AAAA44, 0x66666600,
    0xAA444444, 0x54A854A8, 0x95809580, 0x96969600, 0xA85454A8, 0x80959580, 0xAA141414, 0x96960000, 0xAAAA1414, 0xA05050A0, 0xA0A5A5A0, 0x96000000,
    0x40804080, 0xA9A8A9A8, 0xAAAAAA44, 0x2A4A5254,
];

/// The pixel of the second subset whose index is stored one bit short, with two subsets.
const ANCHOR_TWO: [u8; 64] = [
    15, 15, 15, 15, 15, 15, 15, 15, 15, 15, 15, 15, 15, 15, 15, 15, 15, 2, 8, 2, 2, 8, 8, 15, 2, 8, 2, 2, 8, 8, 2, 2, 15, 15, 6, 8, 2, 8, 15, 15, 2, 8, 2,
    2, 2, 15, 15, 6, 6, 2, 6, 8, 15, 15, 2, 2, 15, 15, 15, 15, 15, 2, 2, 15,
];

/// The same for the second of three subsets.
const ANCHOR_SECOND: [u8; 64] = [
    3, 3, 15, 15, 8, 3, 15, 15, 8, 8, 6, 6, 6, 5, 3, 3, 3, 3, 8, 15, 3, 3, 6, 10, 5, 8, 8, 6, 8, 5, 15, 15, 8, 15, 3, 5, 6, 10, 8, 15, 15, 3, 15, 5, 15,
    15, 15, 15, 3, 15, 5, 5, 5, 8, 5, 10, 5, 10, 8, 13, 15, 12, 3, 3,
];

/// The same for the third of three subsets.
const ANCHOR_THIRD: [u8; 64] = [
    15, 8, 8, 3, 15, 15, 3, 8, 15, 15, 15, 15, 15, 15, 15, 8, 15, 8, 15, 3, 15, 8, 15, 8, 3, 15, 6, 10, 15, 15, 10, 8, 15, 3, 15, 10, 10, 8, 9, 10, 6,
    15, 8, 15, 3, 6, 6, 8, 15, 3, 15, 15, 15, 15, 15, 15, 15, 15, 15, 15, 3, 15, 15, 8,
];

/// How far along from the first endpoint to the second each index stands, out of 64.
const WEIGHTS_2: [u8; 4] = [0, 21, 43, 64];
const WEIGHTS_3: [u8; 8] = [0, 9, 18, 27, 37, 46, 55, 64];
const WEIGHTS_4: [u8; 16] = [0, 4, 9, 13, 17, 21, 26, 30, 34, 38, 43, 47, 51, 55, 60, 64];

fn weight(bits: u8, index: usize) -> u32 {
    (match bits {
        2 => WEIGHTS_2[index],
        3 => WEIGHTS_3[index],
        _ => WEIGHTS_4[index],
    }) as u32
}

/// The block's bits, read from the lowest bit of the first byte up.
struct Bits {
    data: u128,
}

impl Bits {
    fn take(&mut self, count: u8) -> u32 {
        let value = (self.data & ((1u128 << count) - 1)) as u32;
        self.data >>= count;
        value
    }
}

/// The subset each pixel is in, and each subset's anchor pixel.
fn partition(subsets: u8, shape: usize) -> ([u8; 16], [usize; 3]) {
    match subsets {
        2 => (std::array::from_fn(|i| (TWO[shape] >> i & 1) as u8), [0, ANCHOR_TWO[shape] as usize, 0]),
        3 => (std::array::from_fn(|i| (THREE[shape] >> (i * 2) & 3) as u8), [0, ANCHOR_SECOND[shape] as usize, ANCHOR_THIRD[shape] as usize]),
        _ => ([0; 16], [0; 3]),
    }
}

/// Decode one 16-byte block into its 16 pixels, row by row, as red, green, blue, alpha.
/// A block of the reserved mode gives clear black.
pub(crate) fn decode_block(block: &[u8]) -> [[u8; 4]; 16] {
    let mut bits = Bits { data: u128::from_le_bytes(std::array::from_fn(|i| block[i])) };
    let mode = block[0].trailing_zeros() as usize;
    if mode >= 8 {
        return [[0; 4]; 16];
    }
    bits.take(mode as u8 + 1);
    let [subsets, partition_bits, rotation_bits, selection_bits, colour_bits, alpha_bits, endpoint_p, subset_p, index_bits, second_bits] = MODES[mode];
    let shape = bits.take(partition_bits) as usize;
    let rotation = bits.take(rotation_bits);
    let swapped = bits.take(selection_bits) == 1;
    let (subset_of, anchors) = partition(subsets, shape);

    // Endpoints: every red, then every green, then every blue, then every alpha.
    let ends = subsets as usize * 2;
    let mut endpoints = [[0u32; 4]; 6];
    for channel in 0..4 {
        let count = if channel < 3 { colour_bits } else { alpha_bits };
        for endpoint in endpoints.iter_mut().take(ends) {
            endpoint[channel] = bits.take(count);
        }
    }
    let mut extra = [0u32; 6];
    if endpoint_p == 1 {
        for bit in extra.iter_mut().take(ends) {
            *bit = bits.take(1);
        }
    } else if subset_p == 1 {
        for subset in 0..subsets as usize {
            let bit = bits.take(1);
            (extra[subset * 2], extra[subset * 2 + 1]) = (bit, bit);
        }
    }
    let has_extra = endpoint_p == 1 || subset_p == 1;
    for (endpoint, bit) in endpoints.iter_mut().zip(extra).take(ends) {
        for (channel, value) in endpoint.iter_mut().enumerate() {
            let mut count = if channel < 3 { colour_bits } else { alpha_bits } as u32;
            if count == 0 {
                *value = 255;
                continue;
            }
            if has_extra {
                *value = *value << 1 | bit;
                count += 1;
            }
            // Fill eight bits by repeating the top ones below.
            *value <<= 8 - count;
            *value |= *value >> count;
        }
    }

    // Indices: an anchor pixel's index is stored with its top bit left out.
    let mut read = |count: u8, with_anchors: bool| -> [usize; 16] {
        if count == 0 {
            return [0; 16];
        }
        std::array::from_fn(|i| {
            let anchor = i == anchors[subset_of[i] as usize] && (with_anchors || i == 0);
            bits.take(if anchor { count - 1 } else { count }) as usize
        })
    };
    let first = read(index_bits, true);
    let second = read(second_bits, false);
    let (colour, alpha) = match (second_bits, swapped) {
        (0, _) => ((first, index_bits), (first, index_bits)),
        (_, false) => ((first, index_bits), (second, second_bits)),
        (_, true) => ((second, second_bits), (first, index_bits)),
    };

    std::array::from_fn(|i| {
        let subset = subset_of[i] as usize;
        let (low, high) = (endpoints[subset * 2], endpoints[subset * 2 + 1]);
        let blend = |channel: usize, (indices, count): ([usize; 16], u8)| {
            let w = weight(count, indices[i]);
            (((64 - w) * low[channel] + w * high[channel] + 32) >> 6) as u8
        };
        let mut pixel = [blend(0, colour), blend(1, colour), blend(2, colour), blend(3, alpha)];
        if rotation > 0 {
            pixel.swap(3, rotation as usize - 1);
        }
        pixel
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_partition_keeps_its_anchors_in_their_subsets() {
        for shape in 0..64 {
            let (of, anchors) = partition(2, shape);
            assert_eq!((of[0], of[anchors[1]]), (0, 1), "two subsets, shape {shape}");
            let (of, anchors) = partition(3, shape);
            assert_eq!((of[0], of[anchors[1]], of[anchors[2]]), (0, 1, 2), "three subsets, shape {shape}");
        }
    }

    /// 8,192 blocks of made-up bytes, an equal share in each mode, give the pixels another
    /// reader (Pillow 12.2.0) gives for the same bytes, by their CRC-32.
    #[test]
    fn made_up_blocks_decode_as_another_reader_decodes_them() {
        let mut x = 1u64;
        let mut pixels = vec![0u8; 512 * 256 * 4];
        for n in 0..8192usize {
            let mut block = [0u8; 16];
            for byte in &mut block {
                x = x.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
                *byte = (x >> 56) as u8;
            }
            let mode = n % 8;
            block[0] = (block[0] | 1 << mode) & !((1u8 << mode) - 1);
            let (bx, by) = (n % 128, n / 128);
            for (i, pixel) in decode_block(&block).iter().enumerate() {
                let at = ((by * 4 + i / 4) * 512 + bx * 4 + i % 4) * 4;
                pixels[at..at + 4].copy_from_slice(pixel);
            }
        }
        assert_eq!(&pixels[..8], &[40, 144, 98, 255, 28, 112, 116, 255]);
        assert_eq!(crate::crc::crc32(&pixels), 0xC115_BB94);
    }

    /// A block of mode 6 with both endpoints the same colour gives that colour everywhere.
    #[test]
    fn a_one_colour_block_decodes_to_that_colour() {
        // Mode 6: seven bits each for red, green, blue and alpha of two endpoints, then
        // one more low bit for each endpoint.
        let (r, g, b, a) = (0x40u128, 0x15u128, 0x7Fu128, 0x7Fu128);
        let mut word = 1u128 << 6;
        let mut at = 7;
        for value in [r, r, g, g, b, b, a, a] {
            word |= value << at;
            at += 7;
        }
        word |= 0b11 << at;
        let pixels = decode_block(&word.to_le_bytes());
        assert!(pixels.iter().all(|p| *p == [0x81, 0x2B, 0xFF, 0xFF]), "{:?}", pixels[0]);
        assert_eq!(decode_block(&[0; 16]), [[0; 4]; 16]);
    }
}
