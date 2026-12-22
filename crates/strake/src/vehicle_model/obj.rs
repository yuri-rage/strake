//! A small reader for the OBJ files the vehicle models are kept in: objects (`o`), their
//! material names (`usemtl`), vertices, normals and faces. Texture coordinates, groups,
//! smoothing groups and material libraries are ignored; faces are split into triangles as
//! fans (OBJ faces are convex), and a face without normals gets its own flat normal.

use super::P3;

/// One object of the file, under one material.
#[derive(Debug, Clone, Default)]
pub struct Part {
    pub name: String,
    pub material: String,
    /// Triangles: each corner's position and unit normal.
    pub tris: Vec<[(P3, P3); 3]>,
}

fn sub(a: P3, b: P3) -> P3 {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

fn cross(a: P3, b: P3) -> P3 {
    [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]
}

pub fn normalized(v: P3) -> P3 {
    let l = (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt();
    if l > 1e-12 {
        [v[0] / l, v[1] / l, v[2] / l]
    } else {
        [0.0; 3]
    }
}

/// Read `src`. A new part starts at each `o` and at each `usemtl` that changes the material.
pub fn parse(src: &str) -> Result<Vec<Part>, String> {
    let mut v: Vec<P3> = Vec::new();
    let mut vn: Vec<P3> = Vec::new();
    let mut parts: Vec<Part> = Vec::new();
    let mut cur = Part::default();
    let flush = |cur: &mut Part, parts: &mut Vec<Part>| {
        if !cur.tris.is_empty() {
            let next = Part { name: cur.name.clone(), material: cur.material.clone(), tris: Vec::new() };
            parts.push(std::mem::replace(cur, next));
        }
    };
    for (ln, line) in src.lines().enumerate() {
        let err = |what: &str| format!("line {}: {what}", ln + 1);
        let mut it = line.split_whitespace();
        let Some(tag) = it.next() else { continue };
        let floats = |it: std::str::SplitWhitespace| -> Result<P3, String> {
            let f: Vec<f32> =
                it.take(3).map(|s| s.parse::<f32>()).collect::<Result<_, _>>().map_err(|_| err("bad number"))?;
            match f[..] {
                [x, y, z] => Ok([x, y, z]),
                _ => Err(err("expected three numbers")),
            }
        };
        match tag {
            "v" => v.push(floats(it)?),
            "vn" => vn.push(normalized(floats(it)?)),
            "o" => {
                flush(&mut cur, &mut parts);
                cur.name = it.collect::<Vec<_>>().join(" ");
            }
            "usemtl" => {
                let m = it.collect::<Vec<_>>().join(" ");
                if m != cur.material {
                    flush(&mut cur, &mut parts);
                    cur.material = m;
                }
            }
            "f" => {
                // Corners as v, v/vt, v//vn or v/vt/vn; negative indices count from the end.
                let index = |s: &str, n: usize| -> Result<Option<usize>, String> {
                    if s.is_empty() {
                        return Ok(None);
                    }
                    let i: i64 = s.parse().map_err(|_| err("bad index"))?;
                    let k = if i < 0 { n as i64 + i } else { i - 1 };
                    if k < 0 || k as usize >= n {
                        return Err(err("index out of range"));
                    }
                    Ok(Some(k as usize))
                };
                let mut corners: Vec<(P3, Option<P3>)> = Vec::new();
                for c in it {
                    let mut f = c.split('/');
                    let p = index(f.next().unwrap_or(""), v.len())?.ok_or_else(|| err("corner without a vertex"))?;
                    let _vt = f.next();
                    let n = index(f.next().unwrap_or(""), vn.len())?;
                    corners.push((v[p], n.map(|k| vn[k])));
                }
                if corners.len() < 3 {
                    return Err(err("face with fewer than three corners"));
                }
                let flat = normalized(cross(sub(corners[1].0, corners[0].0), sub(corners[2].0, corners[0].0)));
                let corner = |k: usize| (corners[k].0, corners[k].1.unwrap_or(flat));
                for k in 1..corners.len() - 1 {
                    cur.tris.push([corner(0), corner(k), corner(k + 1)]);
                }
            }
            _ => {}
        }
    }
    flush(&mut cur, &mut parts);
    Ok(parts)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_objects_materials_and_fans() {
        let src = "o a\nusemtl body\nv 0 0 0\nv 1 0 0\nv 1 1 0\nv 0 1 0\nf 1 2 3 4\n\
                   o b\nusemtl trim\nvn 0 0 2\nf 1//1 -3//1 -2//1\n";
        let parts = parse(src).unwrap();
        assert_eq!(parts.len(), 2);
        assert_eq!((parts[0].name.as_str(), parts[0].material.as_str()), ("a", "body"));
        assert_eq!(parts[0].tris.len(), 2);
        // No normals given: the face's own, from its winding.
        assert_eq!(parts[0].tris[0][0].1, [0.0, 0.0, 1.0]);
        assert_eq!((parts[1].name.as_str(), parts[1].material.as_str()), ("b", "trim"));
        assert_eq!(parts[1].tris[0][1].0, [1.0, 0.0, 0.0]);
        assert_eq!(parts[1].tris[0][1].1, [0.0, 0.0, 1.0]);
    }

    #[test]
    fn rejects_bad_indices() {
        assert!(parse("v 0 0 0\nf 1 2 3\n").is_err());
        assert!(parse("v 0 0 0\nv 1 0 0\nf 1 2\n").is_err());
    }
}
