#!/usr/bin/env python3
"""Bake a terrain .glb into a compact binary tile map (.rtsmap).

Usage:
    python3 bake_map.py terrain_model.glb map.rtsmap [--preview preview.png]
        [--tile-size 1.0] [--rock-slope 0.9] [--water-level H]

Requires: numpy, pillow.

File format (little endian):
    0   4  magic  b"RTSM"
    4   4  u32    version (1)
    8   2  u16    width  (tiles along X)
    10  2  u16    height (tiles along Z)
    12  4  f32    tile_size (world units)
    16  4  f32    height_scale (world units per height step)
    20  W*H u8     terrain kind per tile, row-major (z * width + x)
    ..  W*H*2 u16  height per tile in steps of height_scale, same order

Terrain kinds: 0 Grass, 1 Sand, 2 Water, 3 Rock  (matches TerrainKind order).
Tile (0, 0) is the corner at (-width/2, -height/2) in world space, so the
map is centered on the origin.
"""
import argparse
import json
import struct
import sys

import numpy as np
from PIL import Image
import io

GRASS, SAND, WATER, ROCK = 0, 1, 2, 3
PALETTE = {
    GRASS: (0, 160, 0),
    SAND: (230, 210, 110),
    WATER: (40, 90, 200),
    ROCK: (130, 130, 130),
}


def load_glb(path):
    d = open(path, "rb").read()
    magic, _ver, _len = struct.unpack("<4sII", d[:12])
    if magic != b"glTF":
        sys.exit("not a .glb file")
    off, js, binary = 12, None, None
    while off < len(d):
        clen, ctype = struct.unpack("<I4s", d[off:off + 8])
        body = d[off + 8:off + 8 + clen]
        if ctype == b"JSON":
            js = json.loads(body)
        elif ctype.startswith(b"BIN"):
            binary = body
        off += 8 + clen
    return js, binary


def read_accessor(js, binary, idx):
    a = js["accessors"][idx]
    v = js["bufferViews"][a["bufferView"]]
    comps = {"SCALAR": 1, "VEC2": 2, "VEC3": 3}[a["type"]]
    dt = {5126: np.float32, 5123: np.uint16, 5125: np.uint32}[a["componentType"]]
    off = v.get("byteOffset", 0) + a.get("byteOffset", 0)
    return np.frombuffer(binary, dtype=dt, count=a["count"] * comps, offset=off).reshape(-1, comps)


def select_terrain_mesh(js, binary):
    """Pick the Terrain mesh (preferring a node/mesh named 'Terrain', else largest XZ footprint)."""
    meshes = js.get("meshes", [])
    if len(meshes) == 1:
        return 0

    node_names_by_mesh = {}
    for node in js.get("nodes", []):
        if "mesh" in node and "name" in node:
            node_names_by_mesh.setdefault(node["mesh"], []).append(node["name"])

    for mi, mesh in enumerate(meshes):
        names = [mesh.get("name", "")] + node_names_by_mesh.get(mi, [])
        if any(n.lower() == "terrain" for n in names):
            return mi

    best_idx, best_area = 0, -1.0
    for mi, mesh in enumerate(meshes):
        prim = mesh["primitives"][0]
        pos = read_accessor(js, binary, prim["attributes"]["POSITION"])
        area = float((pos[:, 0].max() - pos[:, 0].min()) * (pos[:, 2].max() - pos[:, 2].min()))
        if area > best_area:
            best_idx, best_area = mi, area
    return best_idx


def load_terrain(path):
    js, binary = load_glb(path)
    mesh_idx = select_terrain_mesh(js, binary)
    if len(js.get("meshes", [])) > 1:
        mesh_name = js["meshes"][mesh_idx].get("name", f"mesh_{mesh_idx}")
        print(f"selected mesh {mesh_idx} ({mesh_name}) out of {len(js['meshes'])} meshes")
    prim = js["meshes"][mesh_idx]["primitives"][0]
    pos = read_accessor(js, binary, prim["attributes"]["POSITION"]).astype(np.float64)
    uv = read_accessor(js, binary, prim["attributes"]["TEXCOORD_0"]).astype(np.float64)
    idx = read_accessor(js, binary, prim["indices"]).reshape(-1, 3).astype(np.int64)
    tex = None
    img_idx = None
    if "material" in prim and js.get("materials"):
        mat = js["materials"][prim["material"]]
        bct = mat.get("pbrMetallicRoughness", {}).get("baseColorTexture")
        if bct is not None and js.get("textures"):
            img_idx = js["textures"][bct["index"]].get("source")
    if img_idx is None and js.get("images"):
        img_idx = 0
    if img_idx is not None and js.get("images"):
        v = js["bufferViews"][js["images"][img_idx]["bufferView"]]
        o = v.get("byteOffset", 0)
        tex = np.asarray(Image.open(io.BytesIO(binary[o:o + v["byteLength"]])).convert("RGB"))
    return pos, uv, idx, tex


def rasterize(pos, uv, idx, x0, z0, w, h, tile):
    """Sample height and UV at every tile center by walking the triangles."""
    height = np.full((h, w), np.nan)
    suv = np.full((h, w, 2), np.nan)
    for a, b, c in idx:
        pa, pb, pc = pos[a], pos[b], pos[c]
        # Tile centers are at x0 + (i + 0.5) * tile
        minx = min(pa[0], pb[0], pc[0])
        maxx = max(pa[0], pb[0], pc[0])
        minz = min(pa[2], pb[2], pc[2])
        maxz = max(pa[2], pb[2], pc[2])
        i0 = max(int(np.ceil((minx - x0) / tile - 0.5)), 0)
        i1 = min(int(np.floor((maxx - x0) / tile - 0.5)), w - 1)
        j0 = max(int(np.ceil((minz - z0) / tile - 0.5)), 0)
        j1 = min(int(np.floor((maxz - z0) / tile - 0.5)), h - 1)
        if i0 > i1 or j0 > j1:
            continue
        # Barycentric setup in the XZ plane
        det = (pb[2] - pc[2]) * (pa[0] - pc[0]) + (pc[0] - pb[0]) * (pa[2] - pc[2])
        if abs(det) < 1e-12:
            continue
        for j in range(j0, j1 + 1):
            pz = z0 + (j + 0.5) * tile
            for i in range(i0, i1 + 1):
                px = x0 + (i + 0.5) * tile
                l1 = ((pb[2] - pc[2]) * (px - pc[0]) + (pc[0] - pb[0]) * (pz - pc[2])) / det
                l2 = ((pc[2] - pa[2]) * (px - pc[0]) + (pa[0] - pc[0]) * (pz - pc[2])) / det
                l3 = 1.0 - l1 - l2
                if l1 >= -1e-9 and l2 >= -1e-9 and l3 >= -1e-9:
                    height[j, i] = l1 * pa[1] + l2 * pb[1] + l3 * pc[1]
                    suv[j, i] = l1 * uv[a] + l2 * uv[b] + l3 * uv[c]
    return height, suv


def fill_nan(grid):
    """Fill any uncovered tiles with the nearest covered neighbour (edge cases only)."""
    if not np.isnan(grid).any():
        return grid
    out = grid.copy()
    for _ in range(max(grid.shape)):
        mask = np.isnan(out)
        if not mask.any():
            break
        padded = np.pad(out, 1, constant_values=np.nan)
        neigh = np.stack([padded[1 + dj:1 + dj + out.shape[0], 1 + di:1 + di + out.shape[1]]
                          for dj in (-1, 0, 1) for di in (-1, 0, 1)])
        mean = np.nanmean(neigh, axis=0)
        out[mask] = mean[mask]
    return out


def classify_color(rgb):
    """Texture color -> terrain kind. Green = grass, brown/yellow = sand, blue = water, grey = rock."""
    r, g, b = [float(x) for x in rgb]
    if b > r + 25 and b > g + 10:
        return WATER
    if abs(r - g) < 18 and abs(g - b) < 18 and r < 200:
        return ROCK
    if r > g + 15 and r > b + 30:
        return SAND
    return GRASS


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("glb")
    ap.add_argument("out")
    ap.add_argument("--preview")
    ap.add_argument("--tile-size", type=float, default=1.0)
    ap.add_argument("--rock-slope", type=float, default=0.9,
                    help="max height difference per tile (world units) to a neighbour before the tile is Rock")
    ap.add_argument("--water-level", type=float, default=None,
                    help="tiles with height <= this (and not Rock) become Water")
    args = ap.parse_args()

    pos, uv, idx, tex = load_terrain(args.glb)
    tile = args.tile_size
    minx, maxx = pos[:, 0].min(), pos[:, 0].max()
    minz, maxz = pos[:, 2].min(), pos[:, 2].max()
    w = int(round((maxx - minx) / tile))
    h = int(round((maxz - minz) / tile))
    # Center the map on the origin regardless of where the mesh sits.
    x0, z0 = -w * tile / 2.0, -h * tile / 2.0
    # Mesh coordinates already centered for this tool; shift if not.
    shift_x = (minx + maxx) / 2.0
    shift_z = (minz + maxz) / 2.0
    pos = pos - np.array([shift_x, 0.0, shift_z])

    height, suv = rasterize(pos, uv, idx, x0, z0, w, h, tile)
    uncovered = int(np.isnan(height).sum())
    height = fill_nan(height)
    suv[..., 0] = fill_nan(suv[..., 0])
    suv[..., 1] = fill_nan(suv[..., 1])

    # Terrain kind from the baked texture, averaged over a small window.
    kinds = np.zeros((h, w), dtype=np.uint8)
    if tex is not None:
        th, tw = tex.shape[:2]
        r = 4
        for j in range(h):
            for i in range(w):
                px = int(np.clip(suv[j, i, 0] * (tw - 1), 0, tw - 1))
                py = int(np.clip(suv[j, i, 1] * (th - 1), 0, th - 1))
                patch = tex[max(py - r, 0):py + r + 1, max(px - r, 0):px + r + 1].reshape(-1, 3)
                kinds[j, i] = classify_color(patch.mean(axis=0))

    # Water by level, then rock by slope (rock wins: cliffs stay impassable).
    if args.water_level is not None:
        kinds[height <= args.water_level] = WATER
    padded = np.pad(height, 1, mode="edge")
    slope = np.zeros_like(height)
    for dj in (-1, 0, 1):
        for di in (-1, 0, 1):
            if dj == 0 and di == 0:
                continue
            neigh = padded[1 + dj:1 + dj + h, 1 + di:1 + di + w]
            step = np.abs(neigh - height) / (tile * (1.41421356 if dj and di else 1.0))
            slope = np.maximum(slope, step * tile)
    kinds[slope > args.rock_slope] = ROCK

    # Quantize heights to u16 steps.
    hmax = float(height.max())
    height_scale = hmax / 65535.0 if hmax > 0 else 1.0
    # Prefer a "nice" step if the source heights are already quantized (this tool uses 6/32).
    uniq = np.unique(np.round(height, 5))
    if len(uniq) > 1:
        diffs = np.diff(uniq)
        step = float(diffs[diffs > 1e-4].min()) if (diffs > 1e-4).any() else height_scale
        if step > height_scale and np.allclose(height / step, np.round(height / step), atol=1e-3):
            height_scale = step
    hq = np.clip(np.round(height / height_scale), 0, 65535).astype("<u2")

    with open(args.out, "wb") as f:
        f.write(b"RTSM")
        f.write(struct.pack("<I", 1))
        f.write(struct.pack("<HH", w, h))
        f.write(struct.pack("<ff", tile, height_scale))
        f.write(kinds.tobytes())
        f.write(hq.tobytes())

    counts = {n: int((kinds == k).sum()) for n, k in
              (("Grass", GRASS), ("Sand", SAND), ("Water", WATER), ("Rock", ROCK))}
    print(f"map {w}x{h}, tile {tile}, height_scale {height_scale:.5f}, "
          f"height {height.min():.2f}..{height.max():.2f}, uncovered samples {uncovered}")
    print("tiles:", counts, " max slope:", f"{slope.max():.2f}")
    print(f"wrote {args.out} ({20 + w * h * 3} bytes)")

    if args.preview:
        img = np.zeros((h, w, 3), dtype=np.uint8)
        for k, c in PALETTE.items():
            img[kinds == k] = c
        shade = 0.6 + 0.4 * (height / max(hmax, 1e-6))
        img = (img * shade[..., None]).astype(np.uint8)
        # Image row 0 = lowest Z; flip nothing so it matches file order.
        Image.fromarray(img).resize((w * 8, h * 8), Image.NEAREST).save(args.preview)
        print("wrote preview", args.preview)


if __name__ == "__main__":
    main()
