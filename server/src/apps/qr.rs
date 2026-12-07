//! A small QR code maker (byte mode, error correction level M, versions 1 to 10: up to 213
//! bytes), for the "Get it for your phone" links. Model 2 as in ISO/IEC 18004.

/// (data codewords per block for each block, error correction codewords per block), level M.
fn layout(version: usize) -> (Vec<usize>, usize) {
    let (g1, d1, g2, d2, ec) = match version {
        1 => (1, 16, 0, 0, 10),
        2 => (1, 28, 0, 0, 16),
        3 => (1, 44, 0, 0, 26),
        4 => (2, 32, 0, 0, 18),
        5 => (2, 43, 0, 0, 24),
        6 => (4, 27, 0, 0, 16),
        7 => (4, 31, 0, 0, 18),
        8 => (2, 38, 2, 39, 22),
        9 => (3, 36, 2, 37, 22),
        _ => (4, 43, 1, 44, 26),
    };
    let mut blocks = vec![d1; g1];
    blocks.extend(std::iter::repeat_n(d2, g2));
    (blocks, ec)
}

fn alignment(version: usize) -> &'static [usize] {
    match version {
        1 => &[],
        2 => &[6, 18],
        3 => &[6, 22],
        4 => &[6, 26],
        5 => &[6, 30],
        6 => &[6, 34],
        7 => &[6, 22, 38],
        8 => &[6, 24, 42],
        9 => &[6, 26, 46],
        _ => &[6, 28, 50],
    }
}

fn gf_mul(x: u8, y: u8) -> u8 {
    let mut z: u32 = 0;
    for i in (0..8).rev() {
        z = (z << 1) ^ ((z >> 7) * 0x11D);
        z ^= ((y as u32 >> i) & 1) * x as u32;
    }
    z as u8
}

fn rs_divisor(degree: usize) -> Vec<u8> {
    let mut r = vec![0u8; degree];
    r[degree - 1] = 1;
    let mut root = 1u8;
    for _ in 0..degree {
        for j in 0..degree {
            r[j] = gf_mul(r[j], root);
            if j + 1 < degree {
                r[j] ^= r[j + 1];
            }
        }
        root = gf_mul(root, 2);
    }
    r
}

fn rs_remainder(data: &[u8], div: &[u8]) -> Vec<u8> {
    let mut r = vec![0u8; div.len()];
    for b in data {
        let factor = b ^ r.remove(0);
        r.push(0);
        for (i, c) in div.iter().enumerate() {
            r[i] ^= gf_mul(*c, factor);
        }
    }
    r
}

struct Grid {
    size: usize,
    dark: Vec<bool>,
    func: Vec<bool>,
}

impl Grid {
    fn set(&mut self, x: usize, y: usize, d: bool) {
        let i = y * self.size + x;
        self.dark[i] = d;
        self.func[i] = true;
    }
    fn get(&self, x: usize, y: usize) -> bool {
        self.dark[y * self.size + x]
    }
}

fn mask_bit(mask: u8, x: usize, y: usize) -> bool {
    match mask {
        0 => (x + y) % 2 == 0,
        1 => y % 2 == 0,
        2 => x % 3 == 0,
        3 => (x + y) % 3 == 0,
        4 => (x / 3 + y / 2) % 2 == 0,
        5 => x * y % 2 + x * y % 3 == 0,
        6 => (x * y % 2 + x * y % 3) % 2 == 0,
        _ => ((x + y) % 2 + x * y % 3) % 2 == 0,
    }
}

fn draw_format(g: &mut Grid, mask: u8) {
    // level M is 00
    let data = mask as u32;
    let mut rem = data;
    for _ in 0..10 {
        rem = (rem << 1) ^ ((rem >> 9) * 0x537);
    }
    let bits = ((data << 10) | rem) ^ 0x5412;
    let bit = |i: u32| (bits >> i) & 1 != 0;
    let s = g.size;
    for i in 0..=5 {
        g.set(8, i, bit(i as u32));
    }
    g.set(8, 7, bit(6));
    g.set(8, 8, bit(7));
    g.set(7, 8, bit(8));
    for i in 9..15 {
        g.set(14 - i, 8, bit(i as u32));
    }
    for i in 0..8 {
        g.set(s - 1 - i, 8, bit(i as u32));
    }
    for i in 8..15 {
        g.set(8, s - 15 + i, bit(i as u32));
    }
    g.set(8, s - 8, true);
}

fn penalty(g: &Grid) -> u32 {
    let s = g.size;
    let mut p = 0u32;
    // runs of five or more, and finder-like patterns, in rows and columns
    for horizontal in [true, false] {
        for a in 0..s {
            let line: Vec<bool> = (0..s).map(|b| if horizontal { g.get(b, a) } else { g.get(a, b) }).collect();
            let mut run = 1;
            for i in 1..=s {
                if i < s && line[i] == line[i - 1] {
                    run += 1;
                } else {
                    if run >= 5 {
                        p += 3 + (run - 5) as u32;
                    }
                    run = 1;
                }
            }
            let pat = [true, false, true, true, true, false, true];
            for i in 0..s.saturating_sub(6) {
                if line[i..i + 7] == pat {
                    let before = i >= 4 && line[i - 4..i].iter().all(|d| !d);
                    let after = i + 11 <= s && line[i + 7..i + 11].iter().all(|d| !d);
                    if before || after {
                        p += 40;
                    }
                }
            }
        }
    }
    for y in 0..s - 1 {
        for x in 0..s - 1 {
            let c = g.get(x, y);
            if c == g.get(x + 1, y) && c == g.get(x, y + 1) && c == g.get(x + 1, y + 1) {
                p += 3;
            }
        }
    }
    let dark = g.dark.iter().filter(|d| **d).count() as i64;
    let total = (s * s) as i64;
    let k = ((dark * 20 - total * 10).abs() + total - 1) / total - 1;
    p + (k.max(0) as u32) * 10
}

/// The QR code's modules (true = dark), row by row, and its size; None if too long.
pub fn encode(data: &[u8]) -> Option<(usize, Vec<bool>)> {
    let version = (1..=10).find(|v| {
        let (blocks, _) = layout(*v);
        let cap: usize = blocks.iter().sum::<usize>() * 8;
        4 + if *v < 10 { 8 } else { 16 } + data.len() * 8 <= cap
    })?;
    let (blocks, ec) = layout(version);
    let cap = blocks.iter().sum::<usize>();
    // the data bits: byte mode, the length, the bytes, a terminator, padding
    let mut bits: Vec<bool> = vec![];
    let push = |v: u32, n: usize, bits: &mut Vec<bool>| {
        for i in (0..n).rev() {
            bits.push((v >> i) & 1 != 0);
        }
    };
    push(0b0100, 4, &mut bits);
    push(data.len() as u32, if version < 10 { 8 } else { 16 }, &mut bits);
    for b in data {
        push(*b as u32, 8, &mut bits);
    }
    let term = (cap * 8 - bits.len()).min(4);
    push(0, term, &mut bits);
    while bits.len() % 8 != 0 {
        bits.push(false);
    }
    let mut words: Vec<u8> = bits.chunks(8).map(|c| c.iter().fold(0u8, |a, b| (a << 1) | *b as u8)).collect();
    let mut pad = [0xEC, 0x11].into_iter().cycle();
    while words.len() < cap {
        words.push(pad.next().unwrap());
    }
    // error correction per block, then interleaved
    let div = rs_divisor(ec);
    let mut data_blocks = vec![];
    let mut ec_blocks = vec![];
    let mut at = 0;
    for n in &blocks {
        let d = words[at..at + n].to_vec();
        at += n;
        ec_blocks.push(rs_remainder(&d, &div));
        data_blocks.push(d);
    }
    let mut all = vec![];
    for i in 0..*blocks.iter().max().unwrap() {
        for b in &data_blocks {
            if i < b.len() {
                all.push(b[i]);
            }
        }
    }
    for i in 0..ec {
        for b in &ec_blocks {
            all.push(b[i]);
        }
    }
    // function patterns
    let size = 17 + 4 * version;
    let mut g = Grid { size, dark: vec![false; size * size], func: vec![false; size * size] };
    for i in 0..size {
        g.set(6, i, i % 2 == 0);
        g.set(i, 6, i % 2 == 0);
    }
    for (cx, cy) in [(3usize, 3usize), (size - 4, 3), (3, size - 4)] {
        for dy in -4i32..=4 {
            for dx in -4i32..=4 {
                let (x, y) = (cx as i32 + dx, cy as i32 + dy);
                if x >= 0 && y >= 0 && (x as usize) < size && (y as usize) < size {
                    let d = dx.abs().max(dy.abs());
                    g.set(x as usize, y as usize, d != 2 && d != 4);
                }
            }
        }
    }
    let al = alignment(version);
    for (i, &ax) in al.iter().enumerate() {
        for (j, &ay) in al.iter().enumerate() {
            let corner = (i == 0 && j == 0) || (i == 0 && j == al.len() - 1) || (i == al.len() - 1 && j == 0);
            if corner {
                continue;
            }
            for dy in -2i32..=2 {
                for dx in -2i32..=2 {
                    g.set((ax as i32 + dx) as usize, (ay as i32 + dy) as usize, dx.abs().max(dy.abs()) != 1);
                }
            }
        }
    }
    draw_format(&mut g, 0);
    if version >= 7 {
        let mut rem = version as u32;
        for _ in 0..12 {
            rem = (rem << 1) ^ ((rem >> 11) * 0x1F25);
        }
        let vbits = ((version as u32) << 12) | rem;
        for i in 0..18 {
            let d = (vbits >> i) & 1 != 0;
            let a = size - 11 + i % 3;
            let b = i / 3;
            g.set(a, b, d);
            g.set(b, a, d);
        }
    }
    // the codewords, in the zigzag
    let mut i = 0usize;
    let mut right = size as i32 - 1;
    while right >= 1 {
        if right == 6 {
            right = 5;
        }
        for vert in 0..size {
            for j in 0..2 {
                let x = (right - j) as usize;
                let upward = ((right + 1) & 2) == 0;
                let y = if upward { size - 1 - vert } else { vert };
                if !g.func[y * size + x] && i < all.len() * 8 {
                    g.dark[y * size + x] = (all[i >> 3] >> (7 - (i & 7))) & 1 != 0;
                    i += 1;
                }
            }
        }
        right -= 2;
    }
    // the mask with the lowest penalty
    let mut best: Option<(u32, Vec<bool>)> = None;
    for mask in 0..8u8 {
        let mut t = Grid { size, dark: g.dark.clone(), func: g.func.clone() };
        for y in 0..size {
            for x in 0..size {
                if !t.func[y * size + x] && mask_bit(mask, x, y) {
                    t.dark[y * size + x] ^= true;
                }
            }
        }
        draw_format(&mut t, mask);
        let p = penalty(&t);
        if best.as_ref().map(|b| p < b.0).unwrap_or(true) {
            best = Some((p, t.dark));
        }
    }
    best.map(|b| (size, b.1))
}

/// The QR code as an SVG picture (with the quiet zone around it).
pub fn svg(data: &[u8]) -> Option<String> {
    let (size, dark) = encode(data)?;
    let q = 4;
    let mut path = String::new();
    for y in 0..size {
        for x in 0..size {
            if dark[y * size + x] {
                path.push_str(&format!("M{},{}h1v1h-1z", x + q, y + q));
            }
        }
    }
    let n = size + 2 * q;
    Some(format!(
        "<svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"0 0 {n} {n}\" shape-rendering=\"crispEdges\"><rect width=\"{n}\" height=\"{n}\" fill=\"#fff\"/><path d=\"{path}\" fill=\"#000\"/></svg>"
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sizes_and_finders() {
        let (s, d) = encode(b"hello").unwrap();
        assert_eq!(s, 21);
        // the three finder patterns' centers and corners are dark; their separators are light
        for (x, y) in [(3, 3), (s - 4, 3), (3, s - 4), (0, 0), (s - 1, 0), (0, s - 1)] {
            assert!(d[y * s + x]);
        }
        assert!(!d[7 * s + 7] && !d[7 * s + (s - 8)]);
        // the dark module
        assert!(d[(s - 8) * s + 8]);
        let link = b"wishkeeper://connect?llamble=https%3A%2F%2Fllamble.example.com";
        assert_eq!(encode(link).unwrap().0, 17 + 4 * 4);
        assert_eq!(encode(&[b'a'; 213]).unwrap().0, 57);
        assert!(encode(&[b'a'; 214]).is_none());
    }

    #[test]
    fn reed_solomon() {
        // the example from the QR standard's annex (version 1-M, "01234567")
        let data = [0x10, 0x20, 0x0C, 0x56, 0x61, 0x80, 0xEC, 0x11, 0xEC, 0x11, 0xEC, 0x11, 0xEC, 0x11, 0xEC, 0x11];
        let ec = rs_remainder(&data, &rs_divisor(10));
        assert_eq!(ec, vec![0xA5, 0x24, 0xD4, 0xC1, 0xED, 0x36, 0xC7, 0x87, 0x2C, 0x55]);
    }

    #[test]
    fn svg_picture() {
        let s = svg(b"x").unwrap();
        assert!(s.starts_with("<svg") && s.contains("viewBox=\"0 0 29 29\""));
    }
}
