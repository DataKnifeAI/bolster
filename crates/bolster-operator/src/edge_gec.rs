//! Edge Read Aloud `Sec-MS-GEC` v2 (`<16 hex>-<64 hex>`).
//! Protocol is public (rany2/edge-tts#490). Not a product API key.

const WIN_EPOCH: f64 = 11_644_473_600.0;

fn edge_token() -> String {
    ["6A5AA1D4EAFF4E9FB37E23D68491", "D6F4"].concat()
}

const SHA256_INITIAL: [u32; 8] = [
    0x6A09E667, 0xBB67AE85, 0x3C6EF372, 0xA54FF53A, 0x510E527F, 0x9B05688C, 0x1F83D9AB, 0x5BE0CD19,
];
const SHA256_STATE: [u32; 8] = [
    0xFD9FBEA2, 0x91243CE7, 0xBE499094, 0xCD2E1E0A, 0x6C006F49, 0x04BD35AB, 0xFEB0A7E4, 0x03EFFBD2,
];
const SHA256_SCHEDULE: [u32; 14] = [
    0xEB24BF9E, 0x1558691F, 0xA0C09EE2, 0x0CFA32BA, 0xA622EE8C, 0xD1DD9491, 0xC0DD25A0, 0xF9E70AB6,
    0xF0C31573, 0x7058CE4E, 0x7188E606, 0x00E5AB33, 0xD258B060, 0x72766564,
];
const SHA256_K: [u32; 64] = [
    0x428A2F98, 0x71374491, 0xB5C0FBCF, 0xE9B5DBA5, 0x3956C25B, 0x59F111F1, 0x923F82A4, 0xAB1C5ED5,
    0xD807AA98, 0x12835B01, 0x243185BE, 0x550C7DC3, 0x72BE5D74, 0x80DEB1FE, 0x9BDC06A7, 0xC19BF174,
    0xE49B69C1, 0xEFBE4786, 0x0FC19DC6, 0x240CA1CC, 0x2DE92C6F, 0x4A7484AA, 0x5CB0A9DC, 0x76F988DA,
    0x983E5152, 0xA831C66D, 0xB00327C8, 0xBF597FC7, 0xC6E00BF3, 0xD5A79147, 0x06CA6351, 0x14292967,
    0x27B70A85, 0x2E1B2138, 0x4D2C6DFC, 0x53380D13, 0x650A7354, 0x766A0ABB, 0x81C2C92E, 0x92722C85,
    0xA2BFE8A1, 0xA81A664B, 0xC24B8B70, 0xC76C51A3, 0xD192E819, 0xD6990624, 0xF40E3585, 0x106AA070,
    0x19A4C116, 0x1E376C08, 0x2748774C, 0x34B0BCB5, 0x391C0CB3, 0x4ED8AA4A, 0x5B9CCA4F, 0x682E6FF3,
    0x748F82EE, 0x78A5636F, 0x84C87814, 0x8CC70208, 0x90BEFFFA, 0xA4506CEB, 0xBEF9A3F7, 0xC67178F2,
];
const SHA256_ADJUSTMENT: u32 = 0xC9DC06A7;
const SHA256_SIGMA0_ADJUSTMENT: u32 = 0x059C0B80;
const SHA256_SIGMA1_ADJUSTMENT: u32 = 0x000B92C0;
const CS64_COEFFICIENTS: [(u32, u32); 14] = [
    (0xE82E91B1, 0xB32700D0),
    (0x44DE24C6, 0x88DFF51D),
    (0x3BEB65BC, 0x29514038),
    (0xC89C5933, 0xB328CBDF),
    (0x8D1EC211, 0xD405B4D5),
    (0x314EF5D5, 0x26E55F3C),
    (0xE92491B1, 0x607801C6),
    (0xF0A5B9D5, 0x82B2C1FB),
    (0x06064CF3, 0xFA51A3DA),
    (0xDA79FA60, 0x207CC464),
    (0xBED20560, 0x3C3C74F3),
    (0x89F9C9F8, 0xD2D14B61),
    (0x35FA38C6, 0xBB04A2C1),
    (0xCB49E3C6, 0xC5626167),
];
const CS64_FACTOR: u32 = 0x82893933;
const CS64_ADJUSTMENT0: u32 = 0xF2F90B1A;
const CS64_ADJUSTMENT1: u32 = 0x0B1A0000;

fn rol16(v: u32) -> u32 {
    v.rotate_left(16)
}
fn sigma0(v: u32) -> u32 {
    (v >> 7) ^ (v << 25) ^ (v >> 18) ^ (v << 14) ^ (v >> 3)
}
fn sigma1(v: u32) -> u32 {
    (v >> 17) ^ (v << 15) ^ (v >> 19) ^ (v << 13) ^ (v >> 10)
}

fn block_k() -> [u32; 64] {
    let mut k = SHA256_K;
    k[14] = SHA256_ADJUSTMENT;
    k
}

fn sha256_rounds(state: [u32; 8], words: &[u32], first_round: usize) -> [u32; 8] {
    let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut h] = state;
    let constants = if first_round == 14 {
        block_k()
    } else {
        SHA256_K
    };
    let aligned = 64.min(first_round.div_ceil(8) * 8);
    let mut i = first_round;
    while i < aligned {
        let t1 = h
            .wrapping_add(e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25))
            .wrapping_add(g ^ (e & (f ^ g)))
            .wrapping_add(constants[i])
            .wrapping_add(words[i]);
        let t2 = (a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22))
            .wrapping_add((a & b) | (c & (a | b)));
        (a, b, c, d, e, f, g, h) = (t1.wrapping_add(t2), a, b, c, d.wrapping_add(t1), e, f, g);
        i += 1;
    }
    while i < 64 {
        let mut t1 = h
            .wrapping_add(e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25))
            .wrapping_add(g ^ (e & (f ^ g)))
            .wrapping_add(constants[i])
            .wrapping_add(words[i]);
        d = d.wrapping_add(t1);
        h = t1
            .wrapping_add(a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22))
            .wrapping_add((a & b) | (c & (a | b)));
        t1 = g
            .wrapping_add(d.rotate_right(6) ^ d.rotate_right(11) ^ d.rotate_right(25))
            .wrapping_add(f ^ (d & (e ^ f)))
            .wrapping_add(constants[i + 1])
            .wrapping_add(words[i + 1]);
        c = c.wrapping_add(t1);
        g = t1
            .wrapping_add(h.rotate_right(2) ^ h.rotate_right(13) ^ h.rotate_right(22))
            .wrapping_add((h & a) | (b & (h | a)));
        t1 = f
            .wrapping_add(c.rotate_right(6) ^ c.rotate_right(11) ^ c.rotate_right(25))
            .wrapping_add(e ^ (c & (d ^ e)))
            .wrapping_add(constants[i + 2])
            .wrapping_add(words[i + 2]);
        b = b.wrapping_add(t1);
        f = t1
            .wrapping_add(g.rotate_right(2) ^ g.rotate_right(13) ^ g.rotate_right(22))
            .wrapping_add((g & h) | (a & (g | h)));
        t1 = e
            .wrapping_add(b.rotate_right(6) ^ b.rotate_right(11) ^ b.rotate_right(25))
            .wrapping_add(d ^ (b & (c ^ d)))
            .wrapping_add(constants[i + 3])
            .wrapping_add(words[i + 3]);
        a = a.wrapping_add(t1);
        e = t1
            .wrapping_add(f.rotate_right(2) ^ f.rotate_right(13) ^ f.rotate_right(22))
            .wrapping_add((f & g) | (h & (f | g)));
        t1 = d
            .wrapping_add(a.rotate_right(6) ^ a.rotate_right(11) ^ a.rotate_right(25))
            .wrapping_add(c ^ (a & (b ^ c)))
            .wrapping_add(constants[i + 4])
            .wrapping_add(words[i + 4]);
        h = h.wrapping_add(t1);
        d = t1
            .wrapping_add(e.rotate_right(2) ^ e.rotate_right(13) ^ e.rotate_right(22))
            .wrapping_add((e & f) | (g & (e | f)));
        t1 = c
            .wrapping_add(h.rotate_right(6) ^ h.rotate_right(11) ^ h.rotate_right(25))
            .wrapping_add(b ^ (h & (a ^ b)))
            .wrapping_add(constants[i + 5])
            .wrapping_add(words[i + 5]);
        g = g.wrapping_add(t1);
        c = t1
            .wrapping_add(d.rotate_right(2) ^ d.rotate_right(13) ^ d.rotate_right(22))
            .wrapping_add((d & e) | (f & (d | e)));
        t1 = b
            .wrapping_add(g.rotate_right(6) ^ g.rotate_right(11) ^ g.rotate_right(25))
            .wrapping_add(a ^ (g & (h ^ a)))
            .wrapping_add(constants[i + 6])
            .wrapping_add(words[i + 6]);
        f = f.wrapping_add(t1);
        b = t1
            .wrapping_add(c.rotate_right(2) ^ c.rotate_right(13) ^ c.rotate_right(22))
            .wrapping_add((c & d) | (e & (c | d)));
        t1 = a
            .wrapping_add(f.rotate_right(6) ^ f.rotate_right(11) ^ f.rotate_right(25))
            .wrapping_add(h ^ (f & (g ^ h)))
            .wrapping_add(constants[i + 7])
            .wrapping_add(words[i + 7]);
        e = e.wrapping_add(t1);
        a = t1
            .wrapping_add(b.rotate_right(2) ^ b.rotate_right(13) ^ b.rotate_right(22))
            .wrapping_add((b & c) | (d & (b | c)));
        i += 8;
    }
    [a, b, c, d, e, f, g, h]
}

fn expand_sha256_schedule(words: &mut Vec<u32>, first_word: usize) {
    for index in first_word..64 {
        let x = words[index - 2];
        let y = words[index - 15];
        words.push(
            sigma1(x)
                .wrapping_add(words[index - 7])
                .wrapping_add(sigma0(y))
                .wrapping_add(words[index - 16]),
        );
    }
}

fn sha256_init(data: &[u8]) -> [u32; 8] {
    let mut words = vec![0u32; 16];
    words[14] = u32::from_be_bytes([0, data[0], data[1], data[2]]);
    words[15] = u32::from_be_bytes([data[3], data[4], data[5], data[6]]);
    for index in 16..30 {
        let mut value = SHA256_SCHEDULE[index - 16];
        if index >= 16 {
            let s = sigma1(words[index - 2]);
            value = value.wrapping_add(if index == 16 {
                s ^ SHA256_SIGMA1_ADJUSTMENT
            } else {
                s
            });
        }
        if index >= 21 {
            value = value.wrapping_add(words[index - 7]);
        }
        if index >= 29 {
            let s = sigma0(words[index - 15]);
            value = value.wrapping_add(if index == 29 {
                s ^ SHA256_SIGMA0_ADJUSTMENT
            } else {
                s
            });
        }
        words.push(value);
    }
    words.push(
        sigma1(words[28])
            .wrapping_add(words[23])
            .wrapping_add(sigma0(words[15]))
            .wrapping_add(words[14])
            .wrapping_add(SHA256_ADJUSTMENT)
            .wrapping_sub(SHA256_K[14]),
    );
    expand_sha256_schedule(&mut words, 31);
    let working = sha256_rounds(SHA256_STATE, &words, 14);
    let mut state = [0u32; 8];
    for i in 0..8 {
        state[i] = SHA256_INITIAL[i].wrapping_add(working[i]);
    }
    state
}

fn sha256_digest(data: &[u8]) -> [u8; 32] {
    let length = 57 + data.len();
    let mut padded = data[7..].to_vec();
    padded.push(0x80);
    let pad = (55isize - length as isize).rem_euclid(64) as usize;
    padded.extend(std::iter::repeat_n(0u8, pad));
    padded.extend_from_slice(&(length as u64 * 8).to_be_bytes());
    let mut state = sha256_init(&data[..7]);
    for chunk in padded.as_chunks::<64>().0 {
        let mut words = Vec::with_capacity(64);
        for i in 0..16 {
            words.push(u32::from_be_bytes(
                chunk[i * 4..i * 4 + 4].try_into().unwrap(),
            ));
        }
        expand_sha256_schedule(&mut words, 16);
        let working = sha256_rounds(state, &words, 0);
        for i in 0..8 {
            state[i] = state[i].wrapping_add(working[i]);
        }
    }
    let mut out = [0u8; 32];
    for (i, w) in state.iter().enumerate() {
        out[i * 4..i * 4 + 4].copy_from_slice(&w.to_be_bytes());
    }
    out
}

fn words_le4_even(data: &[u8]) -> Vec<u32> {
    let mut padded = data.to_vec();
    while !padded.len().is_multiple_of(4) {
        padded.push(0);
    }
    let mut words: Vec<u32> = padded
        .as_chunks::<4>()
        .0
        .iter()
        .map(|c| u32::from_le_bytes(*c))
        .collect();
    if !words.len().is_multiple_of(2) {
        words.push(0);
    }
    words
}

fn cs64_digest(data: &[u8], digest: &[u8; 32]) -> [u32; 2] {
    let key_a = u32::from_le_bytes(digest[0..4].try_into().unwrap()) | 1;
    let key_b = u32::from_le_bytes(digest[4..8].try_into().unwrap()) | 1;
    let factors = [
        key_a.wrapping_mul(CS64_FACTOR),
        key_b.wrapping_mul(CS64_FACTOR),
    ];
    let mut terms: Vec<u32> = CS64_COEFFICIENTS
        .iter()
        .enumerate()
        .map(|(i, (c, _))| c.wrapping_mul(factors[i % 2]))
        .collect();
    let mut offsets: Vec<u32> = CS64_COEFFICIENTS.iter().map(|(_, o)| *o).collect();
    let mut input = Vec::with_capacity(data.len() + 1);
    input.push(0);
    input.extend_from_slice(data);
    for (index, word) in words_le4_even(&input).into_iter().enumerate() {
        let mut term = word.wrapping_mul(if index % 2 == 0 { key_a } else { key_b });
        let mut offset = rol16(word).wrapping_mul(if index % 2 == 0 {
            0xEF0569FB
        } else {
            0xC31713DB
        });
        if index == 0 {
            term = term.wrapping_add(CS64_ADJUSTMENT0.wrapping_mul(factors[0]));
            offset = offset.wrapping_add(CS64_ADJUSTMENT1);
        }
        terms.push(term);
        offsets.push(offset);
    }
    let mut swap_acc = 0u32;
    let mut swap_last = 0u32;
    let mut state = 0u32;
    let mut acc = 0u32;
    let mut index = 0;
    while index < terms.len() {
        let x = terms[index];
        let y = terms[index + 1];
        let mut t = rol16(offsets[index].wrapping_add(x));
        let mut q = t.wrapping_mul(0x76F50F34);
        swap_acc = swap_acc.wrapping_add(rol16(q).wrapping_mul(0xC3EFEA97).wrapping_add(q));
        t = rol16(offsets[index + 1].wrapping_add(y));
        q = t.wrapping_mul(0x1881CE3C);
        swap_last = rol16(q).wrapping_mul(0x35BD1EC9).wrapping_add(q);
        swap_acc = swap_acc.wrapping_add(swap_last);
        state = state.wrapping_mul(key_a).wrapping_add(x);
        state = rol16(state).wrapping_mul(0xCF98B111);
        state = rol16(state).wrapping_mul(0x87085B9F);
        state = rol16(state).wrapping_mul(0x12CEB96D);
        state = rol16(state).wrapping_mul(0x257E1D83);
        acc = acc.wrapping_add(state);
        t = state.wrapping_mul(key_b).wrapping_add(y);
        t = rol16(t).wrapping_mul(0xA27416F5);
        t = rol16(t).wrapping_mul(0xD38396FF);
        state = rol16(rol16(t).wrapping_mul(0x7C932B89)).wrapping_mul(0xBFA49F69);
        acc = acc.wrapping_add(state);
        index += 2;
    }
    [swap_last ^ state, swap_acc ^ acc]
}

fn hex_upper(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02X}")).collect()
}

pub fn generate_sec_ms_gec_v2_unix(unix: f64) -> String {
    let mut ticks = unix + WIN_EPOCH;
    ticks -= ticks % 300.0;
    ticks *= 10_000_000.0;
    let payload = format!("{:.0}{}", ticks, edge_token());
    let digest = sha256_digest(payload.as_bytes());
    let cs64 = cs64_digest(payload.as_bytes(), &digest);
    let mut cs64_bytes = [0u8; 8];
    cs64_bytes[..4].copy_from_slice(&cs64[0].to_le_bytes());
    cs64_bytes[4..].copy_from_slice(&cs64[1].to_le_bytes());
    format!("{}-{}", hex_upper(&cs64_bytes), hex_upper(&digest))
}

pub fn generate_sec_ms_gec() -> String {
    let unix = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs_f64();
    generate_sec_ms_gec_v2_unix(unix)
}

pub fn edge_client_token() -> String {
    edge_token()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gec_v2_matches_known_unix() {
        assert_eq!(
            generate_sec_ms_gec_v2_unix(1_730_000_000.0),
            "50065ABF67B90F95-49BDAF24D28ECEB38DAEEC84DEAA71E91F92945EA8A47921C58FB4F8F79A4F5E"
        );
        assert_eq!(
            generate_sec_ms_gec_v2_unix(1_700_000_000.0),
            "2CD23A2CA0B2595A-F3C846C370E05F9CC83ACC5F995C5F5D87A4D0F14CE8936A0F902E64099E38A2"
        );
    }
}
