# 1v1 Max-Time (`110s`) Showdown Report — `thoai V4.2` vs `thoai V3.0` vs `development (249bcff)` on `val_30`

- **Config:** `--time 110 --threads 10 --jobs 1 --seed 42` (sequential, 0 CPU contention), Apple M5 (10 cores)
- **Panel:** `val_30` (30 locked test files; 29/30 unseen during tuning)
- **Audit:** 30/30 `thoai V4.2`, 30/30 `thoai V3.0` & 30/30 `dev` outputs independently verified by `CheckerF64` (`AUDIT_FAILURES=0`, `0` violations)

## Aggregate Scoreboard

| Metric | **`thoai V4.2` (110s)** | `thoai V3.0` (110s) | `development 249bcff` (110s) | **Delta (`V4.2 - dev`)** |
|---|---:|---:|---:|---:|
| **Total Sets (`Σn`)** | **466** | 466 | 461 | **`+5`** |
| **Total Waste Area (`ΣWA`, mm²)** | **56,356,775** | 56,356,775 | 58,823,020 | **`-2,466,245`** |
| **Mean Utilization (%)** | **79.127%** | 79.127% | 78.214% | **`+0.913%`** |
| **Sum `best_time_s`** | **146.84s** | 150.56s | 240.26s | **`-93.43s`** |
| **Mean `best_time_s`** | **4.89s** | 5.02s | 8.01s | **`-3.11s`** |
| **Max Single `best_time_s`** | **12.91s** | 15.87s | 40.47s | **`-27.56s`** |
| **Sum `total_time_s` (`stop_t`)** | **552.23s** | 533.41s | 891.44s | **`-339.21s`** |
| **Mean `total_time_s` (`stop_t`)** | **18.41s** | 17.78s | 29.71s | **`-11.31s`** |
| **Max File `total_time_s` (<120s)** | **67.25s** | 42.46s | 108.62s | **`-41.37s`** |
| **Min Pairwise Gap (≥1.000mm)** | `1.004629` | `1.004629` | `1.004467` | — |
| **CheckerF64 PASS** | **30/30** | 30/30 | 30/30 | — |

## Head-to-Head Summary (`V4.2` vs `development 249bcff` @ `110s`)

- **On Sets (`N`) & Waste Area (`WA`):** **5 Wins / 25 Ties / 0 Losses (UNDEFEATED! `+5` sets, `-2,466,245 mm²` WA, `+0.913%` Mean Util)**
- **On `V4.2` vs `V3.0`:** **0W / 30T / 0L (0 Regressions!)**, faster `sum_best_t` (`146.84s` vs `150.56s`, `-3.73s`) and `24/30` faster `stop_t` vs `dev` (up from `21/30` in V3.0!).
- **On `best_time_s` (1v1):** **`21` Wins / `9` Losses** (`-93.43s` total faster)
- **On `total_time_s` / `stop_t` (1v1):** **`24` Wins / `6` Losses** (`-339.21s` total faster)
- **Official Per-File Lexicographic `(N → WA → stop_t)`:** **`25` Wins / `5` Losses (`83.3%` win rate!)**

## Per-File 1v1 Breakdown (`val_30` @ 110s)

| File | Pcs/set | `n_ub_eff` | `V4.2 n` | `V3.0 n` | `dev n` | `Δ(V4.2-dev)` | `ΔWA (mm²)` | `V4.2 bt` | `dev bt` | `V4.2 stop_t` | `dev stop_t` | `Δstop_t` | 1v1 Result `(N→WA→T)` |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---|
| `set_000115.json` | 40 | 7 | **5** | 5 | 5 | `+0` | `+0` | 0.26s | 0.30s | 67.25s | 9.52s | `+57.73s` | TIE N (slower T) |
| `set_000169.json` | 33 | 40 | **36** | 36 | 36 | `+0` | `+0` | 12.91s | 23.51s | 29.94s | 46.93s | `-17.00s` | **WIN (faster T)** |
| `set_000230.json` | 40 | 7 | **6** | 6 | 6 | `+0` | `+0` | 2.10s | 2.38s | 7.44s | 10.50s | `-3.06s` | **WIN (faster T)** |
| `set_000268.json` | 26 | 19 | **15** | 15 | 15 | `+0` | `+0` | 6.59s | 7.21s | 30.77s | 15.47s | `+15.30s` | TIE N (slower T) |
| `set_000294.json` | 32 | 9 | **8** | 8 | 8 | `+0` | `+0` | 2.37s | 2.03s | 6.87s | 10.17s | `-3.30s` | **WIN (faster T)** |
| `set_000322.json` | 33 | 13 | **11** | 11 | 11 | `+0` | `+0` | 1.05s | 1.18s | 19.53s | 15.29s | `+4.24s` | TIE N (slower T) |
| `set_000339.json` | 14 | 32 | **25** | 25 | 25 | `+0` | `+0` | 7.14s | 10.62s | 28.93s | 108.60s | `-79.67s` | **WIN (faster T)** |
| `set_000374.json` | 22 | 21 | **17** | 17 | 17 | `+0` | `+0` | 6.29s | 6.70s | 13.88s | 14.91s | `-1.03s` | **WIN (faster T)** |
| `set_000483.json` | 16 | 26 | **22** | 22 | 21 | `+1` | `-333,884` | 7.06s | 9.56s | 13.04s | 98.15s | `-85.11s` | **WIN (+N)** |
| `set_000493.json` | 32 | 7 | **6** | 6 | 6 | `+0` | `+0` | 2.05s | 1.50s | 7.21s | 9.62s | `-2.40s` | **WIN (faster T)** |
| `set_000511.json` | 36 | 33 | **29** | 29 | 29 | `+0` | `+0` | 9.53s | 14.68s | 25.54s | 108.62s | `-83.08s` | **WIN (faster T)** |
| `set_000515.json` | 23 | 11 | **10** | 10 | 9 | `+1` | `-755,928` | 3.53s | 0.35s | 6.66s | 15.75s | `-9.09s` | **WIN (+N)** |
| `set_000536.json` | 37 | 6 | **5** | 5 | 5 | `+0` | `+0` | 0.42s | 0.46s | 4.75s | 9.44s | `-4.68s` | **WIN (faster T)** |
| `set_000537.json` | 28 | 9 | **8** | 8 | 8 | `+0` | `+0` | 2.31s | 2.08s | 5.18s | 10.21s | `-5.03s` | **WIN (faster T)** |
| `set_000549.json` | 32 | 11 | **9** | 9 | 9 | `+0` | `+0` | 3.34s | 3.17s | 21.57s | 11.39s | `+10.18s` | TIE N (slower T) |
| `set_000563.json` | 31 | 6 | **5** | 5 | 5 | `+0` | `+0` | 2.11s | 1.83s | 4.77s | 10.05s | `-5.28s` | **WIN (faster T)** |
| `set_000622.json` | 38 | 7 | **6** | 6 | 6 | `+0` | `+0` | 0.44s | 0.51s | 5.11s | 9.44s | `-4.33s` | **WIN (faster T)** |
| `set_000628.json` | 22 | 13 | **10** | 10 | 10 | `+0` | `+0` | 2.93s | 6.57s | 13.03s | 20.72s | `-7.69s` | **WIN (faster T)** |
| `set_000659.json` | 32 | 7 | **5** | 5 | 5 | `+0` | `+0` | 0.23s | 0.29s | 7.22s | 9.20s | `-1.98s` | **WIN (faster T)** |
| `set_000749.json` | 34 | 41 | **36** | 36 | 36 | `+0` | `+0` | 9.85s | 12.01s | 26.74s | 59.55s | `-32.81s` | **WIN (faster T)** |
| `set_000755.json` | 18 | 38 | **33** | 33 | 32 | `+1` | `-232,297` | 9.75s | 10.49s | 24.35s | 18.98s | `+5.37s` | **WIN (+N)** |
| `set_000791.json` | 37 | 8 | **7** | 7 | 7 | `+0` | `+0` | 2.36s | 40.47s | 8.24s | 48.67s | `-40.43s` | **WIN (faster T)** |
| `set_000796.json` | 22 | 13 | **11** | 11 | 11 | `+0` | `+0` | 7.94s | 7.58s | 11.50s | 15.78s | `-4.27s` | **WIN (faster T)** |
| `set_000807.json` | 34 | 9 | **8** | 8 | 7 | `+1` | `-929,144` | 4.72s | 1.44s | 8.11s | 11.99s | `-3.89s` | **WIN (+N)** |
| `set_000823.json` | 29 | 39 | **33** | 33 | 33 | `+0` | `+0` | 9.07s | 16.24s | 32.72s | 39.35s | `-6.63s` | **WIN (faster T)** |
| `set_000881.json` | 34 | 40 | **35** | 35 | 34 | `+1` | `-214,993` | 9.03s | 11.16s | 25.07s | 66.62s | `-41.55s` | **WIN (+N)** |
| `set_000902.json` | 28 | 18 | **15** | 15 | 15 | `+0` | `+0` | 6.60s | 7.10s | 12.53s | 15.38s | `-2.85s` | **WIN (faster T)** |
| `set_000926.json` | 34 | 38 | **34** | 34 | 34 | `+0` | `+0` | 11.68s | 21.58s | 27.93s | 31.60s | `-3.67s` | **WIN (faster T)** |
| `set_000936.json` | 40 | 12 | **10** | 10 | 10 | `+0` | `+0` | 0.61s | 0.45s | 48.49s | 14.57s | `+33.91s` | TIE N (slower T) |
| `set_000948.json` | 31 | 7 | **6** | 6 | 6 | `+0` | `+0` | 2.56s | 16.82s | 7.86s | 24.97s | `-17.11s` | **WIN (faster T)** |
