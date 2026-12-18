// Matched binary32 operations, point order, checked counts and output blocks.
use std::io::{Read, Write};

#[derive(Clone, Copy)]
struct Vec2<T> {
    x: T,
    y: T,
}

struct Affine2<T> {
    xx: T,
    xy: T,
    tx: T,
    yx: T,
    yy: T,
    ty: T,
}

impl Affine2<f32> {
    fn transform(&self, p: Vec2<f32>) -> Vec2<f32> {
        Vec2 {
            x: self.xx * p.x + self.xy * p.y + self.tx,
            y: self.yx * p.x + self.yy * p.y + self.ty,
        }
    }
}

fn step(points: &mut [Vec2<f32>], frame: usize) -> u32 {
    let m = Affine2 {
        xx: 0.9998,
        xy: -0.02,
        tx: 0.015625,
        yx: 0.02,
        yy: 0.9998,
        ty: -0.03125,
    };
    let center = Vec2 {
        x: frame as f32 * 0.25 - 8.0,
        y: 1.0,
    };
    let mut hits = 0;
    for p in points {
        *p = m.transform(*p);
        let dx = p.x - center.x;
        let dy = p.y - center.y;
        if dx * dx + dy * dy <= 25.0 {
            hits += 1;
        }
    }
    hits
}

fn run() -> Result<(), i32> {
    let mut header = [0; 4];
    std::io::stdin()
        .lock()
        .read_exact(&mut header)
        .map_err(|_| 3)?;
    let count = u16::from_le_bytes([header[0], header[1]]) as usize;
    let steps = u16::from_le_bytes([header[2], header[3]]) as usize;
    if count > 32768 || steps > 64 {
        return Err(4);
    }
    let mut points = Vec::new();
    points.try_reserve_exact(count).map_err(|_| 1)?;
    for i in 0..count {
        points.push(Vec2 {
            x: (i % 256) as f32 * 0.125 - 16.0,
            y: (i / 256) as f32 * 0.125 - 8.0,
        });
    }
    let mut hits = 0u32;
    for frame in 0..steps {
        hits += step(&mut points, frame);
    }
    let mut out = std::io::stdout().lock();
    out.write_all(&hits.to_le_bytes()).map_err(|_| 2)?;
    let mut bytes = [0; 4096];
    for block in points.chunks(512) {
        for (p, b) in block.iter().zip(bytes.chunks_exact_mut(8)) {
            b[..4].copy_from_slice(&p.x.to_le_bytes());
            b[4..].copy_from_slice(&p.y.to_le_bytes());
        }
        out.write_all(&bytes[..block.len() * 8]).map_err(|_| 2)?;
    }
    out.flush().map_err(|_| 2)
}

fn main() {
    if let Err(code) = run() {
        std::process::exit(code);
    }
}
