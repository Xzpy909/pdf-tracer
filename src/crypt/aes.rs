//! AES (FIPS 197) in CBC mode, with keys of 128 and 256 bits.

use std::sync::LazyLock;

type Block = [u8; 16];

struct Tables {
    /// Replaces bytes, and back.
    sbox: [u8; 256],
    inverse: [u8; 256],
    /// What a byte adds to a column when columns are mixed back, as in `unmix`.
    unmix: [[u8; 4]; 256],
}

static TABLES: LazyLock<Tables> = LazyLock::new(|| {
    let mut sbox = [0; 256];
    // `p` goes through all numbers but zero, and `q` through their inverses.
    let (mut p, mut q) = (1u8, 1u8);
    loop {
        p ^= double(p);
        q ^= q << 1;
        q ^= q << 2;
        q ^= q << 4;
        if q & 0x80 != 0 {
            q ^= 0x09;
        }
        let turned = (1..5).fold(q, |sum, by| sum ^ q.rotate_left(by));
        sbox[usize::from(p)] = turned ^ 0x63;
        if p == 1 {
            break;
        }
    }
    sbox[0] = 0x63;
    let mut inverse = [0; 256];
    for (value, &replaced) in sbox.iter().enumerate() {
        inverse[usize::from(replaced)] = value as u8;
    }
    let unmix = std::array::from_fn(|value| {
        let one = value as u8;
        let two = double(one);
        let four = double(two);
        let eight = double(four);
        [eight ^ four ^ two, eight ^ one, eight ^ four ^ one, eight ^ two ^ one]
    });
    Tables { sbox, inverse, unmix }
});

/// Multiplies by two in the field of AES.
fn double(value: u8) -> u8 {
    value << 1 ^ if value & 0x80 != 0 { 0x1b } else { 0 }
}

fn xor(block: &mut Block, other: &Block) {
    for (byte, other) in block.iter_mut().zip(other) {
        *byte ^= other;
    }
}

pub struct Aes {
    /// One key per round, and one more.
    keys: Vec<Block>,
}

impl Aes {
    /// The key must have 16 or 32 bytes.
    pub fn new(key: &[u8]) -> Self {
        let sbox = &TABLES.sbox;
        let length = key.len() / 4;
        let mut words = key.as_chunks::<4>().0.to_vec();
        let mut round = 1;
        for i in length..4 * (length + 7) {
            let mut word = words[i - 1];
            if i % length == 0 {
                word.rotate_left(1);
                word = word.map(|byte| sbox[usize::from(byte)]);
                word[0] ^= round;
                round = double(round);
            } else if length > 6 && i % length == 4 {
                word = word.map(|byte| sbox[usize::from(byte)]);
            }
            for (byte, before) in word.iter_mut().zip(words[i - length]) {
                *byte ^= before;
            }
            words.push(word);
        }
        let keys = words.as_flattened().as_chunks().0.to_vec();
        Aes { keys }
    }

    fn encrypt_block(&self, block: &mut Block) {
        let sbox = &TABLES.sbox;
        xor(block, &self.keys[0]);
        for (round, key) in self.keys.iter().enumerate().skip(1) {
            let before = *block;
            for (i, byte) in block.iter_mut().enumerate() {
                *byte = sbox[usize::from(before[(i + 4 * (i % 4)) % 16])];
            }
            if round + 1 < self.keys.len() {
                for column in block.as_chunks_mut::<4>().0 {
                    let all = column[0] ^ column[1] ^ column[2] ^ column[3];
                    let before = *column;
                    for i in 0..4 {
                        column[i] ^= all ^ double(before[i] ^ before[(i + 1) % 4]);
                    }
                }
            }
            xor(block, key);
        }
    }

    fn decrypt_block(&self, block: &mut Block) {
        let Tables { inverse, unmix, .. } = &*TABLES;
        for (round, key) in self.keys.iter().enumerate().skip(1).rev() {
            xor(block, key);
            if round + 1 < self.keys.len() {
                for column in block.as_chunks_mut::<4>().0 {
                    let parts = column.map(|byte| unmix[usize::from(byte)]);
                    for (i, byte) in column.iter_mut().enumerate() {
                        *byte = (0..4).fold(0, |sum, j| sum ^ parts[j][(i + 4 - j) % 4]);
                    }
                }
            }
            let before = *block;
            for (i, byte) in before.iter().enumerate() {
                block[(i + 4 * (i % 4)) % 16] = inverse[usize::from(*byte)];
            }
        }
        xor(block, &self.keys[0]);
    }

    /// Encrypts whole blocks. What is left at the end stays as it is.
    pub fn encrypt(&self, start: &Block, data: &mut [u8]) {
        let mut last = *start;
        for block in data.as_chunks_mut::<16>().0 {
            xor(block, &last);
            self.encrypt_block(block);
            last = *block;
        }
    }

    /// Decrypts whole blocks. What is left at the end stays as it is.
    pub fn decrypt(&self, start: &Block, data: &mut [u8]) {
        let mut last = *start;
        for block in data.as_chunks_mut::<16>().0 {
            let encrypted = *block;
            self.decrypt_block(block);
            xor(block, &last);
            last = encrypted;
        }
    }

    /// Decrypts data that starts with a random block and is padded at the end.
    pub fn decrypt_padded(&self, data: &[u8]) -> Vec<u8> {
        let Some((start, rest)) = data.split_first_chunk() else {
            return Vec::new();
        };
        let mut out = rest[..rest.len() / 16 * 16].to_vec();
        self.decrypt(start, &mut out);
        if let Some(&padding @ 1..=16) = out.last() {
            out.truncate(out.len() - usize::from(padding));
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The examples of FIPS 197.
    #[test]
    fn known_blocks() {
        let plain: Block = std::array::from_fn(|i| i as u8 * 0x11);
        for (length, start) in [(16, [0x69, 0xc4, 0xe0, 0xd8]), (32, [0x8e, 0xa2, 0xb7, 0xca])] {
            let key: Vec<u8> = (0..length).collect();
            let aes = Aes::new(&key);
            let mut data = plain;
            aes.encrypt(&[0; 16], &mut data);
            assert_eq!(data[..4], start);
            aes.decrypt(&[0; 16], &mut data);
            assert_eq!(data, plain);
        }
    }

    #[test]
    fn chains_and_padding() {
        let aes = Aes::new(&[7; 16]);
        let start = [9; 16];
        let mut data = b"Whiplash and Moonforge\x0a\x0a\x0a\x0a\x0a\x0a\x0a\x0a\x0a\x0a".to_vec();
        aes.encrypt(&start, &mut data);
        let whole = [&start[..], &data].concat();
        assert_eq!(aes.decrypt_padded(&whole), b"Whiplash and Moonforge");
        assert_eq!(aes.decrypt_padded(&whole[..10]), b"");
    }
}
