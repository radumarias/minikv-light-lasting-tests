//! CRC-64 (the polynomial of xz), sixteen bytes at a time.

const POLY: u64 = 0xC96C_5795_D787_0F42;

/// The state before the first byte. Not zero, so that a run of zeros doesn't check out.
pub const START: u64 = !0;

static TABLES: [[u64; 256]; 16] = tables();

const fn tables() -> [[u64; 256]; 16] {
    let mut t = [[0u64; 256]; 16];
    let mut i = 0;
    while i < 256 {
        let mut c = i as u64;
        let mut bit = 0;
        while bit < 8 {
            c = if c & 1 == 1 { (c >> 1) ^ POLY } else { c >> 1 };
            bit += 1;
        }
        t[0][i] = c;
        i += 1;
    }
    let mut k = 1;
    while k < 16 {
        let mut i = 0;
        while i < 256 {
            let c = t[k - 1][i];
            t[k][i] = (c >> 8) ^ t[0][(c & 0xff) as usize];
            i += 1;
        }
        k += 1;
    }
    t
}

/// The state after `bytes`, going on from `state`.
pub fn update(mut state: u64, bytes: &[u8]) -> u64 {
    let (chunks, rest) = bytes.as_chunks::<16>();
    for chunk in chunks {
        let (a, b) = chunk.split_at(8);
        let a = (u64::from_le_bytes(a.try_into().unwrap()) ^ state).to_le_bytes();
        let mut c = 0;
        for i in 0..8 {
            c ^= TABLES[15 - i][a[i] as usize] ^ TABLES[7 - i][b[i] as usize];
        }
        state = c;
    }
    for &byte in rest {
        state = (state >> 8) ^ TABLES[0][((state ^ byte as u64) & 0xff) as usize];
    }
    state
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_known_value() {
        assert_eq!(!update(START, b"123456789"), 0x995D_C9BB_DF19_39FA);
    }

    #[test]
    fn long_and_short_steps_agree() {
        let bytes: Vec<u8> = (0..1000u32).map(|i| (i * 7 + i / 13) as u8).collect();
        let slow = bytes.iter().fold(START, |s, b| update(s, &[*b]));
        for cut in [0, 1, 15, 16, 17, 500, 1000] {
            assert_eq!(update(update(START, &bytes[..cut]), &bytes[cut..]), slow);
        }
    }
}
