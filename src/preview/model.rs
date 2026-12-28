// Simple Image Viewer - A high-performance, cross-platform image viewer
// Copyright (C) 2024-2026 Simple Image Viewer Contributors
//
// This program is free software: you can redistribute it and/or modify
// it under the terms of the GNU General Public License as published by
// the Free Software Foundation, either version 3 of the License, or
// (at your option) any later version.
//
// This program is distributed in the hope that it will be useful,
// but WITHOUT ANY WARRANTY; without even the implied warranty of
// MERCHANTABILITY or FITNESS FOR A PARTICULAR PURPOSE.  See the
// GNU General Public License for more details.
//
// You should have received a copy of the GNU General Public License
// along with this program.  If not, see <https://www.gnu.org/licenses/>.

//! Geometry only: no material libraries, texture paths, or scripts.
use super::{Output, Request, Result};
use image::{Rgba, RgbaImage};

type Point = [f64; 3];
type Face = [Point; 3];
const MAX_FACES: usize = 1_000_000;
const INVALID: &str = "Invalid or incomplete mesh";
const LIMIT: &str = "Mesh complexity limit exceeded";
const MAX_COORD: f64 = 1e30;

fn point(fields: &mut std::str::SplitAsciiWhitespace<'_>) -> Result<Point> {
    let mut xyz = [0.; 3];
    for x in &mut xyz {
        *x = fields.next().ok_or(INVALID)?.parse().map_err(|_| INVALID)?
    }
    Ok(xyz)
}

fn obj(bytes: &[u8]) -> Result<Vec<Face>> {
    let text = std::str::from_utf8(bytes).map_err(|_| INVALID)?;
    let mut vertices = Vec::new();
    let mut faces = Vec::new();
    for line in text.trim_start_matches('\u{feff}').lines() {
        let mut fields = line
            .split('#')
            .next()
            .unwrap_or("")
            .split_ascii_whitespace();
        match fields.next() {
            Some("v") => {
                if vertices.len() >= 3 * MAX_FACES {
                    return Err(LIMIT.into());
                }
                vertices.push(point(&mut fields)?);
            }
            Some("f") => {
                let mut polygon = Vec::new();
                for token in fields {
                    if polygon.len() >= 4096 {
                        return Err(LIMIT.into());
                    }
                    let idx = token
                        .split('/')
                        .next()
                        .unwrap_or("")
                        .parse::<i64>()
                        .map_err(|_| INVALID)?;
                    let n = if idx < 0 {
                        vertices.len() as i64 + idx
                    } else {
                        idx - 1
                    };
                    polygon.push(*vertices.get(n as usize).ok_or(INVALID)?);
                }
                if polygon.len() < 3 {
                    return Err(INVALID.into());
                }
                if faces.len() + polygon.len() - 2 > MAX_FACES {
                    return Err(LIMIT.into());
                }
                for edge in polygon[1..].windows(2) {
                    faces.push([polygon[0], edge[0], edge[1]]);
                }
            }
            _ => {}
        }
    }
    Ok(faces)
}

fn stl(bytes: &[u8]) -> Result<Vec<Face>> {
    // The 80-byte binary header can itself begin with "solid".
    if let Some(n) = bytes
        .get(80..84)
        .map(|v| u32::from_le_bytes(v.try_into().unwrap()) as usize)
        && n.checked_mul(50) == Some(bytes.len() - 84)
    {
        if n > MAX_FACES {
            return Err(LIMIT.into());
        }
        let mut faces = Vec::with_capacity(n);
        for record in bytes[84..].chunks_exact(50) {
            let face = std::array::from_fn(|i| {
                std::array::from_fn(|j| {
                    let offset = 12 + i * 12 + j * 4;
                    f32::from_le_bytes(record[offset..offset + 4].try_into().unwrap()) as f64
                })
            });
            faces.push(face);
        }
        return Ok(faces);
    }
    let text = std::str::from_utf8(bytes).map_err(|_| INVALID)?;
    let mut faces = Vec::new();
    let mut facet = [[0.; 3]; 3];
    let mut stage = 0;
    for line in text.trim_start_matches('\u{feff}').lines() {
        let mut fields = line.split_ascii_whitespace();
        let Some(first) = fields.next() else { continue };
        stage = match (stage, first.to_ascii_lowercase().as_str()) {
            (0, "solid") => 1,
            (1, "facet") => 2,
            (2, "outer")
                if fields
                    .next()
                    .is_some_and(|s| s.eq_ignore_ascii_case("loop")) =>
            {
                3
            }
            (3..=5, "vertex") => {
                facet[stage - 3] = point(&mut fields)?;
                stage + 1
            }
            (6, "endloop") => 7,
            (7, "endfacet") => {
                if faces.len() >= MAX_FACES {
                    return Err(LIMIT.into());
                }
                faces.push(facet);
                1
            }
            (1, "endsolid") => 0,
            _ => return Err(INVALID.into()),
        };
    }
    if stage != 0 {
        return Err(INVALID.into());
    }
    Ok(faces)
}

fn step(bytes: &[u8]) -> Result<Vec<Face>> {
    let options = stepmesh::Options {
        linear_deflection: 0.04,
        angular_deflection: 0.15,
        max_triangles: Some(MAX_FACES),
        ..Default::default()
    };
    let mesh = stepmesh::read_step(bytes, &options).map_err(|e| e.to_string())?;
    let mut out = Vec::new();
    for solid in mesh.solids {
        if solid.triangles.len() > MAX_FACES - out.len() {
            return Err(LIMIT.into());
        }
        for tri in solid.triangles {
            let vertex = |i: u32| solid.positions.get(i as usize).copied().ok_or(INVALID);
            out.push([vertex(tri[0])?, vertex(tri[1])?, vertex(tri[2])?]);
        }
    }
    Ok(out)
}

fn sub(a: Point, b: Point) -> Point {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}
fn dot(a: Point, b: Point) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}
fn cross([x, y, z]: Point, [u, v, w]: Point) -> Point {
    [y * w - z * v, z * u - x * w, x * v - y * u]
}

fn project(req: &Request, mesh: &mut [Face], w: u32, h: u32) -> Result<()> {
    let (sin, cos) = f64::from(req.view.azimuth).to_radians().sin_cos();
    let (s, c) = f64::from(req.view.elevation).to_radians().sin_cos();
    let mut min = [f64::INFINITY; 3];
    let mut max = [f64::NEG_INFINITY; 3];
    for v in mesh.iter_mut().flatten() {
        if !v.iter().all(|x| x.abs() < MAX_COORD) {
            return Err(INVALID.into());
        }
        let [x, y, z] = *v;
        let r = sin * x - cos * y;
        *v = [cos * x + sin * y, s * r - c * z, c * r + s * z];
        for k in 0..3 {
            min[k] = min[k].min(v[k]);
            max[k] = max[k].max(v[k]);
        }
    }
    let [dx, dy, dz] = sub(max, min);
    if dx.max(dy).max(dz) <= 1e-15 {
        return Err(INVALID.into());
    }
    let scale = 0.84 * (f64::from(w) / dx).min(f64::from(h) / dy);
    if !scale.is_finite() || dz * scale > 1e10 {
        return Err(INVALID.into());
    }
    for v in mesh.iter_mut().flatten() {
        *v = [
            (v[0] - min[0] - dx * 0.5) * scale + w as f64 * 0.5,
            (v[1] - min[1] - dy * 0.5) * scale + h as f64 * 0.5,
            (v[2] - min[2]) * scale,
        ];
    }
    Ok(())
}

fn surface(n: Point) -> Rgba<u8> {
    let diffuse = dot(n, [-0.46, -0.73, 0.50]).max(0.);
    let fill = dot(n, [0.79, -0.18, 0.57]).max(0.);
    let highlight = dot(n, [-0.26, -0.42, 0.865]).max(0.).powi(30) * 62.;
    let light = 0.44 + 0.61 * diffuse + 0.26 * fill;
    let rim = (1. - n[2]).powi(4) * 21.;
    let tint = |k: f64| (k * light + highlight + rim) as u8;
    Rgba([tint(107.), tint(169.), tint(213.), 255])
}

fn draw(req: &Request, mesh: &mut [Face], w: u32, h: u32) -> Result<RgbaImage> {
    project(req, mesh, w, h)?;
    let mut image = RgbaImage::from_fn(w, h, |_, y| {
        let mix = (y * 14 / h) as u8;
        Rgba([248 - mix, 250 - mix, 253 - mix / 2, 255])
    });
    let mut depth = vec![f32::NEG_INFINITY; (w * h) as usize];
    let mut budget = 650_000_000u64;
    let mut visible = false;
    for &[a, b, c] in mesh.iter() {
        let normal = cross(sub(b, a), sub(c, a));
        if normal[2].abs() < 1e-10 {
            continue;
        }
        let factor = normal[2].signum() / dot(normal, normal).sqrt();
        let color = surface(normal.map(|x| x * factor));
        let range = |k: usize, end: u32| {
            let lo = a[k].min(b[k]).min(c[k]).floor() as u32;
            let hi = a[k].max(b[k]).max(c[k]).ceil() as u32;
            lo..hi.min(end)
        };
        let xs = range(0, w);
        let ys = range(1, h);
        budget = budget
            .checked_sub(xs.len() as u64 * ys.len() as u64)
            .ok_or(LIMIT)?;
        let edge = |p: Point, q: Point| {
            let x = (p[1] - q[1]) / normal[2];
            let y = (q[0] - p[0]) / normal[2];
            (
                x,
                y,
                -x * p[0] - y * p[1],
                if req.view.edges { x.hypot(y) * 1.1 } else { 0. },
            )
        };
        let (ux, uy, uc, ue) = edge(b, c);
        let (vx, vy, vc, ve) = edge(c, a);
        let we = edge(a, b).3;
        for y in ys {
            let u0 = uy * (y as f64 + 0.5) + uc;
            let v0 = vy * (y as f64 + 0.5) + vc;
            for x in xs.clone() {
                let u = ux * (x as f64 + 0.5) + u0;
                let v = vx * (x as f64 + 0.5) + v0;
                let t = 1. - u - v;
                if u.min(v).min(t) < -1e-9 {
                    continue;
                }
                let z = (a[2] * u + b[2] * v + c[2] * t) as f32;
                let index = (y * w + x) as usize;
                if z > depth[index] {
                    visible = true;
                    depth[index] = z;
                    let line = req.view.edges && (u < ue || v < ve || t < we);
                    image.put_pixel(x, y, if line { Rgba([25, 57, 82, 255]) } else { color });
                }
            }
        }
    }
    if !visible {
        return Err("No visible faces at this angle".into());
    }
    Ok(image)
}

pub(super) fn render(req: &Request, bytes: &[u8]) -> Result<Output> {
    render_mesh(req, bytes, false, false).map(|(output, _)| output)
}
pub(super) const MAX_CACHE: usize = 16 * 1024 * 1024;
const FACE_BYTES: usize = 9 * 8;

// The host only stores opaque bytes. Even cached coordinates are decoded and
// validated inside a fresh, resource-limited worker before projection.
pub(super) fn render_mesh(
    req: &Request,
    bytes: &[u8],
    cached: bool,
    save: bool,
) -> Result<(Output, Vec<u8>)> {
    req.page(1)?;
    let mut mesh = if cached {
        if bytes.len() > MAX_CACHE || !bytes.len().is_multiple_of(FACE_BYTES) {
            return Err(INVALID.into());
        }
        bytes
            .chunks_exact(FACE_BYTES)
            .map(|face| {
                std::array::from_fn(|v| {
                    std::array::from_fn(|i| {
                        let start = (3 * v + i) * 8;
                        f64::from_le_bytes(face[start..start + 8].try_into().unwrap())
                    })
                })
            })
            .collect::<Vec<Face>>()
    } else {
        match req.ext.as_str() {
            "stl" => stl(bytes)?,
            "step" | "stp" => step(bytes)?,
            "obj" => obj(bytes)?,
            _ => return Err(INVALID.into()),
        }
    };
    let mut encoded = Vec::new();
    if save && mesh.len() <= MAX_CACHE / FACE_BYTES {
        encoded.reserve_exact(mesh.len() * FACE_BYTES);
        for value in mesh.iter().flatten().flatten() {
            encoded.extend_from_slice(&value.to_le_bytes());
        }
    }
    if mesh.is_empty() {
        return Err(INVALID.into());
    }
    let (logical, (w, h)) = req.size(4., 3.)?;
    let multiple = if req.thumbnail.is_some() && w <= 768 {
        2
    } else {
        1
    };
    let rendered = draw(req, &mut mesh, w * multiple, h * multiple)?;
    let pixels = if multiple == 1 {
        rendered
    } else {
        image::imageops::resize(&rendered, w, h, image::imageops::FilterType::Triangle)
    };
    Ok((
        Output {
            pixels,
            logical,
            pages: 1,
            triangles: mesh.len() as u32,
            embedded: false,
        },
        encoded,
    ))
}
