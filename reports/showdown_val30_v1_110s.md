# 1v1 Max-Time (`110s`) Showdown Report — `thoai` vs `development (249bcff)` on `val_30`

- **Config:** `--time 110 --threads 10 --seed 42`, sequential (`jobs=1`, 0 CPU contention), Apple M5 (10 cores)
- **Panel:** `val_30` (30 locked test files; 29/30 unseen during tuning)
- **Audit:** 60/60 outputs independently verified by `CheckerF64` (`0` violations)

## Aggregate Scoreboard

| Metric | `thoai` (110s) | `development 249bcff` (110s) | Delta (`thoai - dev`) | `dev PA2` (30s ref) |
|---|---:|---:|---:|---:|
| **Total Sets (`Σn`)** | **461** | **461** | `+0` | 455 |
| **Total Waste Area (`ΣWA`, mm²)** | **58,327,428** | 58,823,020 | **`-495,592`** | 62,372,556 |
| **Mean Utilization (%)** | **78.397%** | 78.214% | **`+0.184%`** | 76.899% |
| **Sum `best_time_s`** | 318.70s | 240.26s | `+78.44s` | 220.46s |
| **Mean `best_time_s`** | 10.62s | 8.01s | `+2.61s` | 7.35s |
| **Sum `total_time_s`** | 1717.72s | 891.44s | `+826.28s` | 743.45s |
| **Mean `total_time_s`** | 57.26s | 29.71s | `+27.54s` | 24.78s |
| **Max File `total_time_s` (<120s)** | 108.70s | 108.62s | `+0.08s` | 29.16s |
| **Min Pairwise Gap (≥1.000mm)** | `1.004493` | `1.004467` | — | `1.004342` |
| **CheckerF64 PASS** | **30/30** | **30/30** | — | 30/30 |

## Head-to-Head Summary

- **Record on `n_110s`:** **2 Wins / 26 Ties / 2 Losses**
- **Tie-break `best_time_s` wins on tied files:** 7/26 (and `total_time_s` wins: 2/26)
- **Total Waste Area advantage:** **`thoai` saves 495,592 mm²** across `val_30` (`+0.184%` mean util)

### Decisive Files (`Δn != 0`)

- **WIN `set_000515.json`:** `thoai=10` vs `dev=9` (`+1` set, `ΔWA=-755,928 mm²`, `pcs_at_win=230`, `best_t=6.95s` vs `0.35s`)
- **WIN `set_000755.json`:** `thoai=33` vs `dev=32` (`+1` set, `ΔWA=-232,297 mm²`, `pcs_at_win=594`, `best_t=20.65s` vs `10.49s`)
- **LOSS `set_000511.json`:** `thoai=28` vs `dev=29` (`-1` set, `ΔWA=+262,277 mm²`, `pcs_at_target=1044`, `best_t=11.21s` vs `14.68s`)
- **LOSS `set_000926.json`:** `thoai=33` vs `dev=34` (`-1` set, `ΔWA=+230,356 mm²`, `pcs_at_target=1156`, `best_t=17.55s` vs `21.58s`)

## Per-File 1v1 Breakdown (`val_30` @ 110s)

| File | Types | Pcs/set | `n_ub_eff` | `thoai n` | `dev n` | `Δn` | `ΔWA (mm²)` | `thoai best_t` | `dev best_t` | `thoai tot_t` | `dev tot_t` | Result |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---|
| `set_000115.json` | 15 | 40 | 7 | 5 | 5 | `+0` | `+0` | 0.27s | 0.30s | 55.01s | 9.52s | TIE (faster best_t) |
| `set_000169.json` | 15 | 33 | 40 | 36 | 36 | `+0` | `+0` | 13.22s | 23.51s | 71.95s | 46.93s | TIE (faster best_t) |
| `set_000230.json` | 15 | 40 | 7 | 6 | 6 | `+0` | `+0` | 6.38s | 2.38s | 20.53s | 10.50s | TIE |
| `set_000268.json` | 11 | 26 | 19 | 15 | 15 | `+0` | `+0` | 8.51s | 7.21s | 108.60s | 15.47s | TIE |
| `set_000294.json` | 14 | 32 | 9 | 8 | 8 | `+0` | `+0` | 6.36s | 2.03s | 20.39s | 10.17s | TIE |
| `set_000322.json` | 15 | 33 | 13 | 11 | 11 | `+0` | `+0` | 1.24s | 1.18s | 41.40s | 15.29s | TIE |
| `set_000339.json` | 7 | 14 | 32 | 25 | 25 | `+0` | `+0` | 10.56s | 10.62s | 108.64s | 108.60s | TIE (faster best_t) |
| `set_000374.json` | 10 | 22 | 21 | 17 | 17 | `+0` | `+0` | 6.62s | 6.70s | 64.81s | 14.91s | TIE (faster best_t) |
| `set_000483.json` | 6 | 16 | 26 | 21 | 21 | `+0` | `+0` | 9.63s | 9.56s | 108.57s | 98.15s | TIE |
| `set_000493.json` | 14 | 32 | 7 | 6 | 6 | `+0` | `+0` | 6.29s | 1.50s | 20.45s | 9.62s | TIE |
| `set_000511.json` | 16 | 36 | 33 | 28 | 29 | `-1` | `+262,277` | 11.21s | 14.68s | 108.70s | 108.62s | LOSS (-n) |
| `set_000515.json` | 13 | 23 | 11 | 10 | 9 | `+1` | `-755,928` | 6.95s | 0.35s | 21.18s | 15.75s | **WIN (+n)** |
| `set_000536.json` | 15 | 37 | 6 | 5 | 5 | `+0` | `+0` | 0.89s | 0.46s | 20.97s | 9.44s | TIE |
| `set_000537.json` | 16 | 28 | 9 | 8 | 8 | `+0` | `+0` | 6.99s | 2.08s | 21.04s | 10.21s | TIE |
| `set_000549.json` | 15 | 32 | 11 | 9 | 9 | `+0` | `+0` | 8.65s | 3.17s | 42.78s | 11.39s | TIE |
| `set_000563.json` | 11 | 31 | 6 | 5 | 5 | `+0` | `+0` | 6.99s | 1.83s | 21.04s | 10.05s | TIE |
| `set_000622.json` | 16 | 38 | 7 | 6 | 6 | `+0` | `+0` | 0.92s | 0.51s | 22.50s | 9.44s | TIE |
| `set_000628.json` | 12 | 22 | 13 | 10 | 10 | `+0` | `+0` | 6.86s | 6.57s | 32.05s | 20.72s | TIE |
| `set_000659.json` | 15 | 32 | 7 | 5 | 5 | `+0` | `+0` | 0.46s | 0.29s | 32.57s | 9.20s | TIE |
| `set_000749.json` | 16 | 34 | 41 | 36 | 36 | `+0` | `+0` | 22.42s | 12.01s | 108.64s | 59.55s | TIE |
| `set_000755.json` | 9 | 18 | 38 | 33 | 32 | `+1` | `-232,297` | 20.65s | 10.49s | 79.82s | 18.98s | **WIN (+n)** |
| `set_000791.json` | 14 | 37 | 8 | 7 | 7 | `+0` | `+0` | 6.81s | 40.47s | 21.11s | 48.67s | TIE (faster best_t) |
| `set_000796.json` | 11 | 22 | 13 | 11 | 11 | `+0` | `+0` | 70.97s | 7.58s | 85.15s | 15.78s | TIE |
| `set_000807.json` | 16 | 34 | 9 | 7 | 7 | `+0` | `+0` | 0.60s | 1.44s | 108.55s | 11.99s | TIE (faster best_t) |
| `set_000823.json` | 15 | 29 | 39 | 33 | 33 | `+0` | `+0` | 33.30s | 16.24s | 68.50s | 39.35s | TIE |
| `set_000881.json` | 14 | 34 | 40 | 34 | 34 | `+0` | `+0` | 13.42s | 11.16s | 108.57s | 66.62s | TIE |
| `set_000902.json` | 14 | 28 | 18 | 15 | 15 | `+0` | `+0` | 7.20s | 7.10s | 32.52s | 15.38s | TIE |
| `set_000926.json` | 16 | 34 | 38 | 33 | 34 | `-1` | `+230,356` | 17.55s | 21.58s | 108.64s | 31.60s | LOSS (-n) |
| `set_000936.json` | 16 | 40 | 12 | 10 | 10 | `+0` | `+0` | 0.51s | 0.45s | 32.63s | 14.57s | TIE |
| `set_000948.json` | 14 | 31 | 7 | 6 | 6 | `+0` | `+0` | 6.28s | 16.82s | 20.41s | 24.97s | TIE (faster best_t) |
