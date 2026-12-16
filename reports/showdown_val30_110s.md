# 1v1 Max-Time (`110s`) Showdown Report — `thoai V2.3` vs `thoai V1` vs `development (249bcff)` on `val_30`

- **Config:** `--time 110 --threads 10 --seed 42`, sequential (`jobs=1`, 0 CPU contention), Apple M5 (10 cores)
- **Panel:** `val_30` (30 locked test files; 29/30 unseen during tuning)
- **Audit:** 30/30 `thoai V2.3` & 30/30 `dev` outputs independently verified by `CheckerF64` (`0` violations)

## Aggregate Scoreboard

| Metric | **`thoai V2.3` (110s)** | `thoai V1` (110s) | `development 249bcff` (110s) | **Delta (`V2.3 - dev`)** | `dev PA2` (30s ref) |
|---|---:|---:|---:|---:|---:|
| **Total Sets (`Σn`)** | **464** | 461 | 461 | **`+3`** | 455 |
| **Total Waste Area (`ΣWA`, mm²)** | **57,619,803** | 58,327,428 | 58,823,020 | **`-1,203,217`** | 62,372,556 |
| **Mean Utilization (%)** | **78.659%** | 78.397% | 78.214% | **`+0.446%`** | 76.899% |
| **Sum `best_time_s`** | **201.18s** | 318.70s | 240.26s | **`-39.09s`** | 220.46s |
| **Mean `best_time_s`** | **6.71s** | 10.62s | 8.01s | **`-1.30s`** | 7.35s |
| **Sum `total_time_s`** | 1870.55s | 1717.72s | 891.44s | `+979.11s` | 743.45s |
| **Max File `total_time_s` (<120s)** | 108.69s | 108.70s | 108.62s | `+0.07s` | 29.16s |
| **Min Pairwise Gap (≥1.000mm)** | `1.004629` | `1.004493` | `1.004467` | — | `1.004342` |
| **CheckerF64 PASS** | **30/30** | 30/30 | 30/30 | — | 30/30 |

## Head-to-Head Summary

- **Record `V2.3` vs `development 249bcff` (`110s`):** **3 Wins / 27 Ties / 0 Losses (UNDEFEATED!)**
- **Record `V2.3` vs `V1` (`110s`):** **3 Wins / 27 Ties / 0 Losses (0 Regressions!)**
- **Total Waste Area saved vs `dev`:** **`1,203,217 mm²`** (`+0.446%` mean util)
- **Total `best_time_s` faster than `dev`:** **`39.09s` faster** (`6.71s` vs `8.01s` mean; faster on 17/27 tied files)

### Decisive Wins (`thoai V2.3` > `dev 249bcff`)

- **WIN `set_000515.json`:** `V2.3=10` (V1=10) vs `dev=9` (**`+1` set**, `ΔWA=-755,928 mm²`, `230` pcs, `best_t=6.76s` vs `0.35s`)
- **WIN `set_000755.json`:** `V2.3=33` (V1=33) vs `dev=32` (**`+1` set**, `ΔWA=-232,297 mm²`, `594` pcs, `best_t=10.59s` vs `10.49s`)
- **WIN `set_000881.json`:** `V2.3=35` (V1=34) vs `dev=34` (**`+1` set**, `ΔWA=-214,993 mm²`, `1190` pcs, `best_t=11.18s` vs `11.16s`)

## Per-File 1v1 Breakdown (`val_30` @ 110s)

| File | Pcs/set | `n_ub_eff` | `V2.3 n` | `V1 n` | `dev n` | `Δ(V2.3-dev)` | `ΔWA (mm²)` | `V2.3 bt` | `dev bt` | `V2.3 tt` | `dev tt` | Result vs `dev` |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---|
| `set_000115.json` | 40 | 7 | **5** | 5 | 5 | `+0` | `+0` | 0.31s | 0.30s | 48.35s | 9.52s | TIE |
| `set_000169.json` | 33 | 40 | **36** | 36 | 36 | `+0` | `+0` | 16.13s | 23.51s | 108.64s | 46.93s | TIE (faster bt) |
| `set_000230.json` | 40 | 7 | **6** | 6 | 6 | `+0` | `+0` | 6.29s | 2.38s | 20.82s | 10.50s | TIE |
| `set_000268.json` | 26 | 19 | **15** | 15 | 15 | `+0` | `+0` | 6.98s | 7.21s | 108.59s | 15.47s | TIE (faster bt) |
| `set_000294.json` | 32 | 9 | **8** | 8 | 8 | `+0` | `+0` | 6.37s | 2.03s | 45.30s | 10.17s | TIE |
| `set_000322.json` | 33 | 13 | **11** | 11 | 11 | `+0` | `+0` | 1.01s | 1.18s | 66.64s | 15.29s | TIE (faster bt) |
| `set_000339.json` | 14 | 32 | **25** | 25 | 25 | `+0` | `+0` | 10.33s | 10.62s | 108.61s | 108.60s | TIE (faster bt) |
| `set_000374.json` | 22 | 21 | **17** | 17 | 17 | `+0` | `+0` | 6.66s | 6.70s | 50.09s | 14.91s | TIE (faster bt) |
| `set_000483.json` | 16 | 26 | **21** | 21 | 21 | `+0` | `+0` | 9.64s | 9.56s | 108.56s | 98.15s | TIE |
| `set_000493.json` | 32 | 7 | **6** | 6 | 6 | `+0` | `+0` | 6.26s | 1.50s | 28.95s | 9.62s | TIE |
| `set_000511.json` | 36 | 33 | **29** | 28 | 29 | `+0` | `+0` | 11.33s | 14.68s | 108.58s | 108.62s | TIE (faster bt) |
| `set_000515.json` | 23 | 11 | **10** | 10 | 9 | `+1` | `-755,928` | 6.76s | 0.35s | 21.39s | 15.75s | **WIN (+n)** |
| `set_000536.json` | 37 | 6 | **5** | 5 | 5 | `+0` | `+0` | 0.36s | 0.46s | 20.53s | 9.44s | TIE (faster bt) |
| `set_000537.json` | 28 | 9 | **8** | 8 | 8 | `+0` | `+0` | 6.42s | 2.08s | 31.77s | 10.21s | TIE |
| `set_000549.json` | 32 | 11 | **9** | 9 | 9 | `+0` | `+0` | 6.70s | 3.17s | 34.24s | 11.39s | TIE |
| `set_000563.json` | 31 | 6 | **5** | 5 | 5 | `+0` | `+0` | 6.38s | 1.83s | 20.62s | 10.05s | TIE |
| `set_000622.json` | 38 | 7 | **6** | 6 | 6 | `+0` | `+0` | 0.35s | 0.51s | 20.77s | 9.44s | TIE (faster bt) |
| `set_000628.json` | 22 | 13 | **10** | 10 | 10 | `+0` | `+0` | 6.39s | 6.57s | 48.81s | 20.72s | TIE (faster bt) |
| `set_000659.json` | 32 | 7 | **5** | 5 | 5 | `+0` | `+0` | 0.19s | 0.29s | 65.31s | 9.20s | TIE (faster bt) |
| `set_000749.json` | 34 | 41 | **36** | 36 | 36 | `+0` | `+0` | 13.02s | 12.01s | 108.59s | 59.55s | TIE |
| `set_000755.json` | 18 | 38 | **33** | 33 | 32 | `+1` | `-232,297` | 10.59s | 10.49s | 44.68s | 18.98s | **WIN (+n)** |
| `set_000791.json` | 37 | 8 | **7** | 7 | 7 | `+0` | `+0` | 6.39s | 40.47s | 21.20s | 48.67s | TIE (faster bt) |
| `set_000796.json` | 22 | 13 | **11** | 11 | 11 | `+0` | `+0` | 7.30s | 7.58s | 33.30s | 15.78s | TIE (faster bt) |
| `set_000807.json` | 34 | 9 | **7** | 7 | 7 | `+0` | `+0` | 0.51s | 1.44s | 108.54s | 11.99s | TIE (faster bt) |
| `set_000823.json` | 29 | 39 | **33** | 33 | 33 | `+0` | `+0` | 11.07s | 16.24s | 108.63s | 39.35s | TIE (faster bt) |
| `set_000881.json` | 34 | 40 | **35** | 34 | 34 | `+1` | `-214,993` | 11.18s | 11.16s | 108.59s | 66.62s | **WIN (+n)** |
| `set_000902.json` | 28 | 18 | **15** | 15 | 15 | `+0` | `+0` | 6.97s | 7.10s | 32.83s | 15.38s | TIE (faster bt) |
| `set_000926.json` | 34 | 38 | **34** | 33 | 34 | `+0` | `+0` | 12.50s | 21.58s | 108.69s | 31.60s | TIE (faster bt) |
| `set_000936.json` | 40 | 12 | **10** | 10 | 10 | `+0` | `+0` | 0.54s | 0.45s | 108.55s | 14.57s | TIE |
| `set_000948.json` | 31 | 7 | **6** | 6 | 6 | `+0` | `+0` | 6.25s | 16.82s | 20.39s | 24.97s | TIE (faster bt) |
