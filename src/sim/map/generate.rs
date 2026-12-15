use super::terrain::TerrainKind;
use super::Map;

const SIZE: u32 = 32;

pub fn test_map() -> Map {
    let mut tiles = vec![TerrainKind::Grass; (SIZE * SIZE) as usize];
    let idx = |x: i32, z: i32| (z as u32 * SIZE + x as u32) as usize;

    // --- Lake with a sand shore ---------------------------------------
    let (cx, cz) = (23, 12);
    for z in 0..SIZE as i32 {
        for x in 0..SIZE as i32 {
            let dx = (x - cx) as f32;
            let dz = (z - cz) as f32;
            let dist = (dx * dx + dz * dz).sqrt();

            // Deterministic wobble (no RNG, no sin/cos) so the edge isn't a perfect circle
            let wobble = ((x * 7 + z * 13) % 5) as f32 * 0.2; // 0.0 ..= 0.8

            if dist < 3.5 + wobble {
                tiles[idx(x, z)] = TerrainKind::Water;
            } else if dist < 5.0 + wobble {
                tiles[idx(x, z)] = TerrainKind::Sand;
            }
        }
    }

    // --- Rock ridge with a pass ---------------------------------------
    for z in 2..30 {
        if (14..18).contains(&z) {
            continue; // the gap
        }
        let jog = (z / 5) % 2; // shifts the wall by one tile every 5 rows
        let x = 14 + jog;
        tiles[idx(x, z)] = TerrainKind::Rock;
        tiles[idx(x + 1, z)] = TerrainKind::Rock; // two tiles thick, no diagonal leaks
    }

    // --- Keep the spawn area clear (runs last, so it always wins) -----
    for z in 5..13 {
        for x in 3..12 {
            tiles[idx(x, z)] = TerrainKind::Grass;
        }
    }

    Map::from_tiles(SIZE, SIZE, tiles)
}
