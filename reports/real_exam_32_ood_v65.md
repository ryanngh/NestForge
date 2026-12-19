# Real-Competition Out-of-Distribution (OOD) Stress & V6.5 Hardening Report (`real_exam_32`)

To prevent any blind spots on unseen IT Hackathon 2026 Qualifier/Finals geometry that never appears in `train/*.json` (which contains 0 circles, only 52–75 vertices, `diam <= 583 mm`, and only `6000×1500` sheets), we constructed **32 strictly DOCX-valid OOD test cases** across 8 categories (4 files/category) and ran full `--time 60 --threads 10 --jobs 1 --seed 42` stress testing plus independent `CheckerF64` (`--verify`) auditing.

- **Total Independent `CheckerF64` Audit:** **`38 / 38 PASS`** (`32 / 32` V6.4 initial OOD scan + `6 / 6` V6.5 targeted OOD re-check; **`0` crashes, `0` panics, `0 WA`**).

## 1. V6.5 Critical OOD Hardening — Before vs After (6-File Verification Gate, 60s)

| OOD Test File | Failure Mode Exposed in V6.4 | V6.4 Result | **V6.5 Result** | Key Impact (`N → Speed / Memory`) | `CheckerF64` |
|---|---|---:|---:|---|:---:|
| `cat1_03_circles_max_radius_750.json` | Exact sheet-width circle (`r = 750 = W/2`): 64-gon vertex spike + inflation exceeded `w_jagua` → `n = 0` | `n_lbf = 0`, `N = 0` (`0.00%`) | **`n_lbf = 3`, `N = 3` (`71.65%`)** | **`+3 N`**, solved in **`0.113s`** (`min_edge=0.000000`, `min_gap=1.0176 mm`) | **PASS** |
| `cat4_04_diagonal_rod_6080x35.json` | Diagonal-only `6080×35` rod: `PieceOrientCache` checked only `height <= w_jagua`, missing `width <= l_target` | `n_lbf = 0`, `N = 12`, `bt = 57.70s`, `tt = 58.39s` | **`n_lbf = 8`, `N = 12`, `bt = 7.83s`, `tt = 39.0s`** | **`7.4×` faster `best_t`**, **`-19.4s`** total time | **PASS** |
| `cat8_01_huge_offset_50k.json` | Raw input coords at `±50k..80k mm`: `f32` truncation eroded wall margin to `0.00136 mm` & broke BLF | `n_lbf = 4`, `min_edge = 0.00136 mm`, `tt = 58.5s` | **`n_lbf = 17`, `min_edge = 0.00351 mm`, `tt = 30.8s`** | **`4.25×` higher `n_lbf`**, full `f64` wall margin, **`-27.7s`** faster | **PASS** |
| `cat5_02_high_n_mixed_2000pcs.json` | Dense `N×N` `GlsWeights` (`1,980` pcs) drove `659.5 MB` peak RSS & L3 cache thrashing | `N = 84`, `tt = 58.6s`, RSS `659.5 MB` | **`N = 84`, `tt = 57.2s`, RSS `152.0 MB`** | **`4.3×` lower RSS**, **`8.6×` lower footprint** (`475.5 → 55.0 MB`) | **PASS** |
| `cat5_04_ultra_high_n_2400pcs.json` | Ultra-high piece count (`2,400` pcs, `2,040` placed) memory/cache stress | `N = 85`, `tt = 50.1s`, RSS `659.5 MB` | **`N = 85`, `tt = 45.7s`, RSS `152.0 MB`** | **`-4.4s` faster**, **`4.3×` lower RSS** | **PASS** |
| `cat8_03_sheet_square_3000x3000.json` | Alternate Finals sheet (`3000×3000`) with hardcoded `6000 mm` bailout/razor constants | `N = 15` (`81.72%`), `tt = 21.0s` | **`N = 15` (`81.72%`), `tt = 15.6s`** | **`-5.4s` faster** via proportional `l_scale = l_target / 6001.0` | **PASS** |

## 2. Summary Across All 8 OOD Competition Categories (32 Files, 60s, 32/32 `CheckerF64` PASS)

| Category | Coverage (4 files each) | Key Verified Results (`--time 60`, `100% CheckerF64 PASS`) |
|---|---|---|
| **Cat 1 — Circles & Mixed** | Equal circles, multi-radius (`r=20..260`), exact `r=W/2=750`, mixed circles + concave polygons | `cat1_02`: `17/19` (`86.34%`); `cat1_04`: `23/27` (`82.64%`); `cat1_03` (`r=750`): fixed **`0 → 3`** (`71.65%`, `0.113s`) in V6.5 |
| **Cat 2 — High-Vertex CNC (`126..256v`)** | Filleted brackets (`161v`), gears (`240v`), airfoils (`256v` DOCX max), high-res garments (`219v`) | `cat2_01`: `18/20` (`86.74%`); `cat2_03` (`256v`): `27/37` (`70.77%`, `0` errors); `cat2_04`: `11/14` (`75.66%`) |
| **Cat 3 — Deep Concave & Cavities** | C-channels + inserts, E-combs/H-frames, 240° crescent hooks, non-flippable L/R jigsaw mirrors | `cat3_04`: `21/23` (`86.73%`); `cat3_01`: `19/22` (`82.95%`, `+3` over LBF); `cat3_02`: `17/21` (`79.32%`) |
| **Cat 4 — Giant / Slender / Tilted** | `2400 mm` tilted beams (`28..52°`), slender needles (`1200×22`), giant L-frames (`1850×680`), `6080×35` diagonal rod | `cat4_02`: **`39/40` (`91.36%`)**; `cat4_03`: **optimal `7/7` (`87.17%`)**; `cat4_04`: fixed `n_lbf 0 → 8`, **`7.4×` faster** in V6.5 |
| **Cat 5 — High-N Scale (`1,414..2,400` pcs)** | `n_UB = 95..101`, up to `2,400` total pieces (polygons & mixed circles) | `cat5_01`: `85/92` (`89.07%`); `cat5_04`: `85/97` (`84.29%`, `2,040` pcs); V6.5 hybrid sparse `GlsWeights` cut peak RSS **`659.5 → 152.0 MB`** |
| **Cat 6 — Low-N & 30-Type Ceiling** | Impossible `n=0`, tight `n=1`, large `n=4`, max DOCX `30` types / `40` pcs/set | `cat6_01`: `n=0` in `0.000s`; `cat6_02`: **optimal `1/1`** (`0.012s`); `cat6_03`: **optimal `4/4`** (`85.10%`); `cat6_04`: `12/14` (`79.12%`) |
| **Cat 7 — Oblique Lattices** | 60° triangles, hexagons, 35° parallelograms, 72° 5-point stars | `cat7_01`: `19/21` (`85.68%`); `cat7_03`: `32/37` (`84.80%`); `cat7_02`: `21/25` (`83.10%`); `cat7_04`: `19/27` (`67.89%`) |
| **Cat 8 — Numerical Torture & Alt Sheets** | `±50k..80k` raw offsets, collinear + `0.05 mm` bevels (6 dec), `3000×3000` & `4000×1000` sheets | `cat8_01`: fixed `f64` centering (`n_lbf 4 → 17`, `min_edge 0.00351 mm`); `cat8_03`: `15/18` (`81.72%`, `-5.4s`); `cat8_04`: `11/13` (`80.70%`) |

## 3. Root-Cause Fixes Shipped in V6.5

1. **`f64` Origin-Shift Centering (`src/preprocess.rs`, `src/export.rs`):** Subtracts exact `f64` bbox center when `max(|x|, |y|) > 1000.0` before `remove_collinear_vertices` and `f32` conversion (`[0.0, 0.0]` on standard `train/*.json` → bit-for-bit unchanged).
2. **Flat-Topped High-Res Circle Proxy (`src/geometry.rs`, `src/preprocess.rs`, `src/export.rs`):** Phase-shifts circumscribed regular polygons by `PI / sides` (`128` sides for `r >= 200`), trims only the `<= 0.01 mm` wall-tangent overshoot when `2*r == W` (preserving full `>= 1.005 mm` pairwise gap everywhere), and snaps circle center within `<= 0.01 mm` cleanly into `[r, L-r] × [r, W-r]`.
3. **Full Sheet `(W, L)` Orientation Filter & Diagonal Fallback (`src/solver/constructive.rs`):** Checks both `height <= w_jagua` and `width <= l_target`, falling back to analytical diagonal probes around `±atan2(w_jagua, l_target)` plus a `720`-step (`0.25°`) scan when standard angles fail.
4. **Hybrid Dense/Sparse `GlsWeights` (`src/solver/gls.rs`, `relax.rs`, `multilevel.rs`):** Keeps flat `Vec<f32>` for `n <= 600` (zero latency impact) and switches to `FxHashMap<u64, f32>` for `n > 600` (cutting peak RSS `4.3×` and memory footprint `8.6×`).
5. **Proportional Sheet Scaling (`src/solver/gls.rs`):** Scales absolute-mm bailout and razor thresholds by `l_scale = (l_target / 6001.0).clamp(0.25, 4.0)` (`1.0` exactly on `6000×1500` Qualifier sheets).
