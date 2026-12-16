# 1v1 Max-Time (`110s`) Showdown Report — `thoai V5.4` vs `thoai V4.2` vs `development (249bcff)` on `val_30`

- **Config:** `--time 110 --threads 10 --jobs 1 --seed 42` (sequential, 0 CPU contention), Apple M5 (10 cores)
- **Panel:** `val_30` (30 locked test files; 29/30 unseen during tuning)
- **Audit:** 30/30 `thoai V5.4`, 30/30 `thoai V4.2` & 30/30 `dev` outputs independently verified by `CheckerF64` (`AUDIT_FAILURES=0`, `0` violations)

## Aggregate Scoreboard (`(N → Speed / stop_t)`)

| Metric | **`thoai V5.4` (110s)** | `thoai V4.2` (110s) | `development 249bcff` (110s) | **Delta (`V5.4 - dev`)** |
|---|---:|---:|---:|---:|
| **Total Sets (`Σn`)** | **466** | 466 | 461 | **`+5`** |
| **Sum `total_time_s` (`stop_t`)** | **513.34s** | 552.23s | 891.44s | **`-378.10s`** |
| **Mean `total_time_s` (`stop_t`)** | **17.11s** | 18.41s | 29.71s | **`-12.60s`** |
| **Mean Tail (`stop_t - best_t`)** | **10.11s** | 13.51s | 21.71s | **`-11.59s`** |
| **Max File `total_time_s` (<120s)** | **79.77s** | 67.25s | 108.62s | **`-28.84s`** |
| **Total Waste Area (`ΣWA`, mm²)** | **56,356,775** | 56,356,775 | 58,823,020 | **`-2,466,245`** |
| **Mean Utilization (%)** | **79.127%** | 79.127% | 78.214% | **`+0.913%`** |
| **Sum `best_time_s`** | **209.99s** | 146.84s | 240.26s | **`-30.27s`** |
| **Min Pairwise Gap (≥1.000mm)** | `1.004618` | `1.004629` | `1.004467` | — |
| **CheckerF64 PASS** | **30/30** | 30/30 | 30/30 | — |

## Head-to-Head Summary (`V5.4` vs `development 249bcff` @ `110s`)

- **Official Per-File `(N → Speed / stop_t)`:** **`25` Wins / `5` Losses (`83.3%` win rate!)**
- **On Sets (`N`):** **5 Wins / 25 Ties / 0 Losses (UNDEFEATED! `+5` sets, `-2,466,245 mm²` WA)**
- **On `total_time_s` / `stop_t` (1v1):** **`25` Wins / `5` Losses** (`-378.10s` vs `dev`, `-38.89s` vs V4.2)
- **On `best_time_s` (1v1):** **`19` Wins / `11` Losses** (`-30.27s` vs `dev`)

## Per-File 1v1 Breakdown (`val_30` @ 110s)

| File | Pcs/set | `n_ub_eff` | `V5.4 n` | `V4.2 n` | `dev n` | `Δ(V5.4-dev)` | `V5.4 bt` | `dev bt` | `V5.4 stop_t` | `dev stop_t` | `Δstop_t` | 1v1 Result `(N→Speed)` |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---|
| `set_000115.json` | 40 | 7 | **5** | 5 | 5 | `+0` | 0.26s | 0.30s | 9.08s | 9.52s | `-0.44s` | **WIN (faster T)** |
| `set_000169.json` | 33 | 40 | **36** | 36 | 36 | `+0` | 10.82s | 23.51s | 19.43s | 46.93s | `-27.50s` | **WIN (faster T)** |
| `set_000230.json` | 40 | 7 | **6** | 6 | 6 | `+0` | 1.99s | 2.38s | 8.88s | 10.50s | `-1.62s` | **WIN (faster T)** |
| `set_000268.json` | 26 | 19 | **15** | 15 | 15 | `+0` | 6.57s | 7.21s | 21.97s | 15.47s | `+6.51s` | TIE N (slower T) |
| `set_000294.json` | 32 | 9 | **8** | 8 | 8 | `+0` | 2.39s | 2.03s | 6.82s | 10.17s | `-3.35s` | **WIN (faster T)** |
| `set_000322.json` | 33 | 13 | **11** | 11 | 11 | `+0` | 1.09s | 1.18s | 15.97s | 15.29s | `+0.68s` | TIE N (slower T) |
| `set_000339.json` | 14 | 32 | **25** | 25 | 25 | `+0` | 7.27s | 10.62s | 23.51s | 108.60s | `-85.09s` | **WIN (faster T)** |
| `set_000374.json` | 22 | 21 | **17** | 17 | 17 | `+0` | 6.36s | 6.70s | 20.68s | 14.91s | `+5.77s` | TIE N (slower T) |
| `set_000483.json` | 16 | 26 | **22** | 22 | 21 | `+1` | 7.21s | 9.56s | 13.25s | 98.15s | `-84.90s` | **WIN (+N)** |
| `set_000493.json` | 32 | 7 | **6** | 6 | 6 | `+0` | 2.08s | 1.50s | 4.80s | 9.62s | `-4.81s` | **WIN (faster T)** |
| `set_000511.json` | 36 | 33 | **29** | 29 | 29 | `+0` | 9.64s | 14.68s | 18.96s | 108.62s | `-89.66s` | **WIN (faster T)** |
| `set_000515.json` | 23 | 11 | **10** | 10 | 9 | `+1` | 2.98s | 0.35s | 5.81s | 15.75s | `-9.94s` | **WIN (+N)** |
| `set_000536.json` | 37 | 6 | **5** | 5 | 5 | `+0` | 0.46s | 0.46s | 4.77s | 9.44s | `-4.66s` | **WIN (faster T)** |
| `set_000537.json` | 28 | 9 | **8** | 8 | 8 | `+0` | 2.34s | 2.08s | 5.51s | 10.21s | `-4.70s` | **WIN (faster T)** |
| `set_000549.json` | 32 | 11 | **9** | 9 | 9 | `+0` | 3.33s | 3.17s | 9.46s | 11.39s | `-1.94s` | **WIN (faster T)** |
| `set_000563.json` | 31 | 6 | **5** | 5 | 5 | `+0` | 2.15s | 1.83s | 4.84s | 10.05s | `-5.20s` | **WIN (faster T)** |
| `set_000622.json` | 38 | 7 | **6** | 6 | 6 | `+0` | 0.42s | 0.51s | 5.12s | 9.44s | `-4.32s` | **WIN (faster T)** |
| `set_000628.json` | 22 | 13 | **10** | 10 | 10 | `+0` | 3.00s | 6.57s | 11.68s | 20.72s | `-9.04s` | **WIN (faster T)** |
| `set_000659.json` | 32 | 7 | **5** | 5 | 5 | `+0` | 0.27s | 0.29s | 7.31s | 9.20s | `-1.89s` | **WIN (faster T)** |
| `set_000749.json` | 34 | 41 | **36** | 36 | 36 | `+0` | 8.22s | 12.01s | 18.27s | 59.55s | `-41.27s` | **WIN (faster T)** |
| `set_000755.json` | 18 | 38 | **33** | 33 | 32 | `+1` | 10.92s | 10.49s | 18.80s | 18.98s | `-0.18s` | **WIN (+N)** |
| `set_000791.json` | 37 | 8 | **7** | 7 | 7 | `+0` | 2.43s | 40.47s | 8.54s | 48.67s | `-40.14s` | **WIN (faster T)** |
| `set_000796.json` | 22 | 13 | **11** | 11 | 11 | `+0` | 4.55s | 7.58s | 13.95s | 15.78s | `-1.83s` | **WIN (faster T)** |
| `set_000807.json` | 34 | 9 | **8** | 8 | 7 | `+1` | 4.48s | 1.44s | 8.16s | 11.99s | `-3.83s` | **WIN (+N)** |
| `set_000823.json` | 29 | 39 | **33** | 33 | 33 | `+0` | 9.79s | 16.24s | 34.76s | 39.35s | `-4.59s` | **WIN (faster T)** |
| `set_000881.json` | 34 | 40 | **35** | 35 | 34 | `+1` | 9.07s | 11.16s | 18.23s | 66.62s | `-48.39s` | **WIN (+N)** |
| `set_000902.json` | 28 | 18 | **15** | 15 | 15 | `+0` | 75.33s | 7.10s | 79.77s | 15.38s | `+64.40s` | TIE N (slower T) |
| `set_000926.json` | 34 | 38 | **34** | 34 | 34 | `+0` | 11.62s | 21.58s | 20.82s | 31.60s | `-10.79s` | **WIN (faster T)** |
| `set_000936.json` | 40 | 12 | **10** | 10 | 10 | `+0` | 0.57s | 0.45s | 66.27s | 14.57s | `+51.69s` | TIE N (slower T) |
| `set_000948.json` | 31 | 7 | **6** | 6 | 6 | `+0` | 2.37s | 16.82s | 7.90s | 24.97s | `-17.07s` | **WIN (faster T)** |
