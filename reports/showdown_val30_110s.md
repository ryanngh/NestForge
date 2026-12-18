# 1v1 Max-Time (`110s`) Showdown Report — `thoai V6.4/V6.5` vs `thoai V5.4` vs `development (249bcff)` on `val_30`

- **Config:** `--time 110 --threads 10 --jobs 1 --seed 42` (sequential, 0 CPU contention), Apple M5 (10 cores)
- **Panel:** `val_30` (30 locked test files; 29/30 unseen during tuning; V6.5 is bit-for-bit identical to V6.4 on `6000×1500` polygons with `max_abs <= 1000` & `n <= 600`)
- **Audit:** 30/30 `thoai V6.4`, 30/30 `thoai V5.4` & 30/30 `dev` outputs independently verified by `CheckerF64` (`AUDIT_FAILURES=0`, `0` violations)

## Aggregate Scoreboard (`(N → Speed / stop_t)`)

| Metric | **`thoai V6.4/V6.5` (110s)** | `thoai V5.4` (110s) | `development 249bcff` (110s) | **Delta (`V6.4 - V5.4`)** | **Delta (`V6.4 - dev`)** |
|---|---:|---:|---:|---:|---:|
| **Total Sets (`Σn`)** | **468** | 466 | 461 | **`+2` (`2W/28T/0L`)** | **`+7` (`7W/23T/0L`)** |
| **Mean Utilization (%)** | **79.486%** | 79.127% | 78.214% | **`+0.359%`** | **`+1.272%`** |
| **Total Waste Area (`ΣWA`, mm²)** | **55,386,619** | 56,356,775 | 58,823,020 | **`-970,156`** | **`-3,436,401`** |
| **Sum `total_time_s` (`stop_t`)** | **870.92s** | 513.34s | 891.44s | `+357.58s` | **`-20.52s`** |
| **Mean `total_time_s` (`stop_t`)** | **29.03s** | 17.11s | 29.71s | `+11.92s` | **`-0.68s`** |
| **Max File `total_time_s` (<120s)** | **83.01s** | 79.77s | 108.62s | `+3.24s` | **`-25.61s`** |
| **Sum `best_time_s`** | **279.25s** | 209.99s | 240.26s | `+69.26s` | `+38.99s` |
| **Min Pairwise Gap (≥1.000mm)** | `1.004511` | `1.004618` | `1.004467` | — | — |
| **CheckerF64 PASS** | **30/30** | 30/30 | 30/30 | **0 WA** | **0 WA** |

## Head-to-Head Summary

- **vs `thoai V5.4` (110s):** **`+2` Sets (`2W / 28T / 0L` — ZERO regressions!)**:
  1. `set_000339.json`: **`25 → 26 (+1 N)`** (`76.27% → 79.32%`, `best_t = 26.25s`, solved by **Wave-2 Mode 9 + `RAZOR-RALLY`**)
  2. `set_000936.json`: **`10 → 11 (+1 N)`** (`77.29% → 85.02%`, `+7.73 pp`, `best_t = 79.14s`, solved by unthrottled `Step90(t3)` S2 BURST + parallel `S3 UNFREEZE → Continuous3D`)
  - Plus anchor speedup: `set_000902.json` **`15`** solved in `44.37s` (**`-30.96s` faster `best_t`**, `-16.99s` faster `stop_t` vs V5.4).
- **vs `development 249bcff` (110s):**
  - **On Sets (`N`):** **`7` Wins / `23` Ties / `0` Losses (UNDEFEATED! `+7` sets, `-3,436,401 mm²` WA)**
  - **Official Per-File `(N → Speed / stop_t)`:** **`18` Wins / `12` Losses** (while finishing `-20.52s` faster in total wall time and `-25.61s` lower max file time!)
- **Wave-2 `rotate_solution_180` survival:** **`11 / 11` (`100%`)** preserved Wave-1 elite (`w2_star <= w1_best + 1 mm`).

## Per-File 1v1 Breakdown (`val_30` @ 110s)

| File | Pcs/set | `n_ub_eff` | `V6.4 n` | `V5.4 n` | `dev n` | `Δ(V6.4-dev)` | `V6.4 bt` | `dev bt` | `V6.4 stop_t` | `dev stop_t` | `Δstop_t` | 1v1 Result `(N→Speed)` |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---|
| `set_000115.json` | 40 | 7 | **5** | 5 | 5 | `+0` | 0.26s | 0.30s | 28.81s | 9.52s | `+19.29s` | TIE N (slower T) |
| `set_000169.json` | 33 | 40 | **36** | 36 | 36 | `+0` | 11.03s | 23.51s | 36.94s | 46.93s | `-9.99s` | **WIN (faster T)** |
| `set_000230.json` | 40 | 7 | **6** | 6 | 6 | `+0` | 2.03s | 2.38s | 10.96s | 10.50s | `+0.46s` | TIE N (slower T) |
| `set_000268.json` | 26 | 19 | **15** | 15 | 15 | `+0` | 6.53s | 7.21s | 52.81s | 15.47s | `+37.34s` | TIE N (slower T) |
| `set_000294.json` | 32 | 9 | **8** | 8 | 8 | `+0` | 2.35s | 2.03s | 7.06s | 10.17s | `-3.11s` | **WIN (faster T)** |
| `set_000322.json` | 33 | 13 | **11** | 11 | 11 | `+0` | 0.99s | 1.18s | 26.22s | 15.29s | `+10.93s` | TIE N (slower T) |
| `set_000339.json` | 14 | 32 | **26** | 25 | 25 | `+1` | 26.25s | 10.62s | 55.77s | 108.60s | `-52.83s` | **WIN (+N)** |
| `set_000374.json` | 22 | 21 | **17** | 17 | 17 | `+0` | 6.24s | 6.70s | 35.40s | 14.91s | `+20.49s` | TIE N (slower T) |
| `set_000483.json` | 16 | 26 | **22** | 22 | 21 | `+1` | 7.17s | 9.56s | 35.99s | 98.15s | `-62.16s` | **WIN (+N)** |
| `set_000493.json` | 32 | 7 | **6** | 6 | 6 | `+0` | 2.05s | 1.50s | 7.37s | 9.62s | `-2.24s` | **WIN (faster T)** |
| `set_000511.json` | 36 | 33 | **29** | 29 | 29 | `+0` | 8.81s | 14.68s | 40.94s | 108.62s | `-67.68s` | **WIN (faster T)** |
| `set_000515.json` | 23 | 11 | **10** | 10 | 9 | `+1` | 3.23s | 0.35s | 7.81s | 15.75s | `-7.94s` | **WIN (+N)** |
| `set_000536.json` | 37 | 6 | **5** | 5 | 5 | `+0` | 1.61s | 0.46s | 7.84s | 9.44s | `-1.59s` | **WIN (faster T)** |
| `set_000537.json` | 28 | 9 | **8** | 8 | 8 | `+0` | 2.40s | 2.08s | 6.02s | 10.21s | `-4.20s` | **WIN (faster T)** |
| `set_000549.json` | 32 | 11 | **9** | 9 | 9 | `+0` | 3.89s | 3.17s | 34.31s | 11.39s | `+22.92s` | TIE N (slower T) |
| `set_000563.json` | 31 | 6 | **5** | 5 | 5 | `+0` | 2.09s | 1.83s | 5.02s | 10.05s | `-5.03s` | **WIN (faster T)** |
| `set_000622.json` | 38 | 7 | **6** | 6 | 6 | `+0` | 0.41s | 0.51s | 11.82s | 9.44s | `+2.38s` | TIE N (slower T) |
| `set_000628.json` | 22 | 13 | **10** | 10 | 10 | `+0` | 2.95s | 6.57s | 33.36s | 20.72s | `+12.64s` | TIE N (slower T) |
| `set_000659.json` | 32 | 7 | **5** | 5 | 5 | `+0` | 0.31s | 0.29s | 25.50s | 9.20s | `+16.30s` | TIE N (slower T) |
| `set_000749.json` | 34 | 41 | **36** | 36 | 36 | `+0` | 7.89s | 12.01s | 43.05s | 59.55s | `-16.50s` | **WIN (faster T)** |
| `set_000755.json` | 18 | 38 | **33** | 33 | 32 | `+1` | 10.00s | 10.49s | 27.95s | 18.98s | `+8.97s` | **WIN (+N)** |
| `set_000791.json` | 37 | 8 | **7** | 7 | 7 | `+0` | 2.35s | 40.47s | 8.56s | 48.67s | `-40.11s` | **WIN (faster T)** |
| `set_000796.json` | 22 | 13 | **11** | 11 | 11 | `+0` | 4.17s | 7.58s | 10.51s | 15.78s | `-5.27s` | **WIN (faster T)** |
| `set_000807.json` | 34 | 9 | **8** | 8 | 7 | `+1` | 3.59s | 1.44s | 6.93s | 11.99s | `-5.06s` | **WIN (+N)** |
| `set_000823.json` | 29 | 39 | **33** | 33 | 33 | `+0` | 8.09s | 16.24s | 62.00s | 39.35s | `+22.65s` | TIE N (slower T) |
| `set_000881.json` | 34 | 40 | **35** | 35 | 34 | `+1` | 13.89s | 11.16s | 43.44s | 66.62s | `-23.18s` | **WIN (+N)** |
| `set_000902.json` | 28 | 18 | **15** | 15 | 15 | `+0` | 44.37s | 7.10s | 62.78s | 15.38s | `+47.40s` | TIE N (slower T) |
| `set_000926.json` | 34 | 38 | **34** | 34 | 34 | `+0` | 12.04s | 21.58s | 41.84s | 31.60s | `+10.24s` | TIE N (slower T) |
| `set_000936.json` | 40 | 12 | **11** | 10 | 10 | `+1` | 79.14s | 0.45s | 83.01s | 14.57s | `+68.44s` | **WIN (+N)** |
| `set_000948.json` | 31 | 7 | **6** | 6 | 6 | `+0` | 3.11s | 16.82s | 10.88s | 24.97s | `-14.09s` | **WIN (faster T)** |
