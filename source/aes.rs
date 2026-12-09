//! AES-128 decryption in CBC mode, written from the standard (FIPS-197), for the encrypted
//! entries of packed archives. Only decryption is here; nothing is encrypted.

use std::sync::OnceLock;

fn mul(mut a: u8, mut b: u8) -> u8 {
    let mut out = 0;
    while b != 0 {
        if b & 1 != 0 {
            out ^= a;
        }
        a = (a << 1) ^ if a & 0x80 != 0 { 0x1B } else { 0 };
        b >>= 1;
    }
    out
}

struct Tables {
    sbox: [u8; 256],
    inverse: [u8; 256],
}

fn tables() -> &'static Tables {
    static T: OnceLock<Tables> = OnceLock::new();
    T.get_or_init(|| {
        let mut sbox = [0u8; 256];
        let mut inverse = [0u8; 256];
        for x in 0..256usize {
            // The multiplicative inverse is x^254; 0 maps to 0.
            let mut inv = 1u8;
            for _ in 0..254 {
                inv = mul(inv, x as u8);
            }
            if x == 0 {
                inv = 0;
            }
            let s = inv ^ inv.rotate_left(1) ^ inv.rotate_left(2) ^ inv.rotate_left(3) ^ inv.rotate_left(4) ^ 0x63;
            sbox[x] = s;
            inverse[s as usize] = x as u8;
        }
        Tables { sbox, inverse }
    })
}

/// The 11 round keys of a 128-bit key.
fn round_keys(key: &[u8; 16]) -> [[u8; 16]; 11] {
    let sbox = &tables().sbox;
    let mut w = [[0u8; 4]; 44];
    for i in 0..4 {
        w[i].copy_from_slice(&key[i * 4..i * 4 + 4]);
    }
    let mut rcon = 1u8;
    for i in 4..44 {
        let mut t = w[i - 1];
        if i % 4 == 0 {
            t = [sbox[t[1] as usize] ^ rcon, sbox[t[2] as usize], sbox[t[3] as usize], sbox[t[0] as usize]];
            rcon = mul(rcon, 2);
        }
        for k in 0..4 {
            w[i][k] = w[i - 4][k] ^ t[k];
        }
    }
    let mut out = [[0u8; 16]; 11];
    for (r, key) in out.iter_mut().enumerate() {
        for c in 0..4 {
            key[c * 4..c * 4 + 4].copy_from_slice(&w[r * 4 + c]);
        }
    }
    out
}

fn decrypt_block(keys: &[[u8; 16]; 11], block: &mut [u8; 16]) {
    let inverse = &tables().inverse;
    let add = |s: &mut [u8; 16], k: &[u8; 16]| s.iter_mut().zip(k).for_each(|(a, b)| *a ^= b);
    let unshift_unsub = |s: &mut [u8; 16]| {
        let old = *s;
        for c in 0..4 {
            for r in 0..4 {
                s[c * 4 + r] = inverse[old[((c + 4 - r) % 4) * 4 + r] as usize];
            }
        }
    };
    add(block, &keys[10]);
    for round in (1..10).rev() {
        unshift_unsub(block);
        add(block, &keys[round]);
        for c in 0..4 {
            let [a, b, d, e] = [block[c * 4], block[c * 4 + 1], block[c * 4 + 2], block[c * 4 + 3]];
            block[c * 4] = mul(a, 14) ^ mul(b, 11) ^ mul(d, 13) ^ mul(e, 9);
            block[c * 4 + 1] = mul(a, 9) ^ mul(b, 14) ^ mul(d, 11) ^ mul(e, 13);
            block[c * 4 + 2] = mul(a, 13) ^ mul(b, 9) ^ mul(d, 14) ^ mul(e, 11);
            block[c * 4 + 3] = mul(a, 11) ^ mul(b, 13) ^ mul(d, 9) ^ mul(e, 14);
        }
    }
    unshift_unsub(block);
    add(block, &keys[0]);
}

/// Decrypt `data`, a whole number of 16-byte blocks, in CBC mode.
pub fn decrypt_cbc(key: &[u8; 16], iv: &[u8; 16], data: &[u8]) -> Result<Vec<u8>, String> {
    if data.len() % 16 != 0 {
        return Err(format!("{} encrypted bytes are not whole 16-byte blocks", data.len()));
    }
    let keys = round_keys(key);
    let mut out = Vec::with_capacity(data.len());
    let mut before = *iv;
    for chunk in data.chunks_exact(16) {
        let mut block: [u8; 16] = chunk.try_into().unwrap();
        decrypt_block(&keys, &mut block);
        out.extend(block.iter().zip(&before).map(|(a, b)| a ^ b));
        before.copy_from_slice(chunk);
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hex(s: &str) -> Vec<u8> {
        (0..s.len()).step_by(2).map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap()).collect()
    }

    #[test]
    fn standard_example() {
        // FIPS-197 appendix C.1.
        let key: [u8; 16] = hex("000102030405060708090a0b0c0d0e0f").try_into().unwrap();
        let plain = decrypt_cbc(&key, &[0; 16], &hex("69c4e0d86a7b0430d8cdb78070b4c55a")).unwrap();
        assert_eq!(plain, hex("00112233445566778899aabbccddeeff"));
    }

    #[test]
    fn cbc_chains_blocks() {
        // NIST SP 800-38A, F.2.2, first two blocks.
        let key: [u8; 16] = hex("2b7e151628aed2a6abf7158809cf4f3c").try_into().unwrap();
        let iv: [u8; 16] = hex("000102030405060708090a0b0c0d0e0f").try_into().unwrap();
        let data = hex("7649abac8119b246cee98e9b12e9197d5086cb9b507219ee95db113a917678b2");
        assert_eq!(decrypt_cbc(&key, &iv, &data).unwrap(), hex("6bc1bee22e409f96e93d7e117393172aae2d8a571e03ac9c9eb76fac45af8e51"));
        assert!(decrypt_cbc(&key, &iv, &data[..20]).is_err());
    }
}
