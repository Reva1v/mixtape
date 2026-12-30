//! Reads a code of `qr::svg` back, for tests: of this crate and, by path, of the room's.

/// The dark modules of the picture, by its own path (`M{x} {y}h1v1…` for each), and its side.
pub fn modules(svg: &str) -> (usize, Vec<(usize, usize)>) {
    let side = svg.split("viewBox=\"0 0 ").nth(1).unwrap().split(' ').next().unwrap().parse().unwrap();
    let path = svg.split("d=\"").nth(1).unwrap().split('"').next().unwrap();
    let dark = path
        .split('M')
        .skip(1)
        .map(|m| {
            let (x, rest) = m.split_once(' ').unwrap();
            (x.parse().unwrap(), rest.split('h').next().unwrap().parse().unwrap())
        })
        .collect();
    (side, dark)
}

/// Reads the picture as a camera would: 4 pixels a module.
pub fn read(svg: &str) -> String {
    const PX: usize = 4;
    let (side, dark) = modules(svg);
    let mut pixels = vec![255u8; side * PX * side * PX];
    for (x, y) in dark {
        for dy in 0..PX {
            let row = (y * PX + dy) * side * PX + x * PX;
            pixels[row..row + PX].fill(0);
        }
    }
    let mut image = rqrr::PreparedImage::prepare_from_greyscale(side * PX, side * PX, |x, y| pixels[y * side * PX + x]);
    let grids = image.detect_grids();
    assert_eq!(grids.len(), 1, "one code is seen");
    grids[0].decode().unwrap().1
}
