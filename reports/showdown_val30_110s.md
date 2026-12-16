# 1v1 Max-Time (`110s`) Showdown Report — `thoai V3.0` vs `thoai V2.3` vs `development (249bcff)` on `val_30`

- **Config:** `--time 110 --threads 10 --jobs 1 --seed 42` (sequential, 0 CPU contention), Apple M5 (10 cores)
- **Panel:** `val_30` (30 locked test files; 29/30 unseen during tuning)
- **Audit:** 30/30 `thoai V3.0` & 30/30 `dev` outputs independently verified by `CheckerF64` (`AUDIT_FAILURES=0`, `0` violations)

## Aggregate Scoreboard

| Metric | **`thoai V3.0` (110s)** | `thoai V2.3` (110s) | `development 249bcff` (110s) | **Delta (`V3.0 - dev`)** | `dev PA2` (30s ref) |
|---|---:|---:|---:|---:|---:|
| **Total Sets (`Σn`)** | **466** | 464 | 461 | **`+5`** | 455 |
| **Total Waste Area (`ΣWA`, mm²)** | **56,356,775** | 57,619,803 | 58,823,020 | **`-2,466,245`** | 62,372,556 |
| **Mean Utilization (%)** | **79.127%** | 78.659% | 78.214% | **`+0.913%`** | 76.899% |
| **Sum `best_time_s`** | **150.56s** | 201.18s | 240.26s | **`-89.70s`** | 220.46s |
| **Mean `best_time_s`** | **5.02s** | 6.71s | 8.01s | **`-2.99s`** | 7.35s |
| **Max Single `best_time_s`** | **15.87s** | 16.13s | 40.47s | **`-24.60s`** | 28.51s |
| **Sum `total_time_s` (`stop_t`)** | **533.41s** | 1870.55s | 891.44s | **`-358.03s`** | 743.45s |
| **Mean `total_time_s` (`stop_t`)** | **17.78s** | 62.35s | 29.71s | **`-11.93s`** | 24.78s |
| **Max File `total_time_s` (<120s)** | **42.46s** | 108.69s | 108.62s | **`-66.15s`** | 29.16s |
| **Min Pairwise Gap (≥1.000mm)** | `1.004629` | `1.004629` | `1.004467` | — | `1.004342` |
| **CheckerF64 PASS** | **30/30** | 30/30 | 30/30 | — | 30/30 |

## Head-to-Head Summary (`V3.0` vs `development 249bcff` @ `110s`)

- **On Sets (`N`) & Waste Area (`WA`):** **5 Wins / 25 Ties / 0 Losses (UNDEFEATED! `+5` sets, `-2,466,245 mm²` WA, `+0.913%` Mean Util)**
- **On `V3.0` vs `V2.3`:** **2 Wins / 28 Ties / 0 Losses (0 Regressions! `+2` new world-record sets, `-1,337.1s` faster total runtime — `3.5×` faster!)**
- **On `best_time_s` (1v1):** **`22` Wins / `8` Losses** (`-89.70s` total faster)
- **On `total_time_s` / `stop_t` (1v1):** **`21` Wins / `9` Losses** (`-358.03s` total faster, max file `42.46s` vs `108.62s`)
- **Official Per-File Lexicographic `(N → WA → stop_t)`:** **`22` Wins / `8` Losses** (up from `6/30` in V2.3!)

### 5 Decisive `+N` Wins (`thoai V3.0` > `dev 249bcff`)

- **WIN `set_000483.json`:** `V3.0=22` (V2.3=21) vs `dev=21` (**`+1` set**, `ΔWA=-333,884 mm²`, `352` pcs, `best_t=6.96s`, `stop_t=16.38s` vs `98.15s`) *(NEW V3.0 RECORD!)*
- **WIN `set_000515.json`:** `V3.0=10` (V2.3=10) vs `dev=9` (**`+1` set**, `ΔWA=-755,928 mm²`, `230` pcs, `best_t=3.46s`, `stop_t=9.64s` vs `15.75s`)
- **WIN `set_000755.json`:** `V3.0=33` (V2.3=33) vs `dev=32` (**`+1` set**, `ΔWA=-232,297 mm²`, `594` pcs, `best_t=9.88s`, `stop_t=24.83s` vs `18.98s`)
- **WIN `set_000807.json`:** `V3.0=8` (V2.3=7) vs `dev=7` (**`+1` set**, `ΔWA=-929,144 mm²`, `272` pcs, `best_t=5.22s`, `stop_t=11.70s` vs `11.99s`) *(NEW V3.0 RECORD!)*
- **WIN `set_000881.json`:** `V3.0=35` (V2.3=35) vs `dev=34` (**`+1` set**, `ΔWA=-214,993 mm²`, `1190` pcs, `best_t=9.64s`, `stop_t=25.75s` vs `66.62s`)

## Per-File 1v1 Breakdown (`val_30` @ 110s)

| File | Pcs/set | `n_ub_eff` | `V3.0 n` | `V2.3 n` | `dev n` | `Δ(V3-dev)` | `ΔWA (mm²)` | `V3 bt` | `dev bt` | `V3 stop_t` | `dev stop_t` | `Δstop_t` | 1v1 Result `(N→WA→T)` |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---|
| `set_000115.json` | 40 | 7 | **5** | 5 | 5 | `+0` | `+0` | 0.26s | 0.30s | 16.12s | 9.52s | `+6.60s` | TIE N (slower T) |
| `set_000169.json` | 33 | 40 | **36** | 36 | 36 | `+0` | `+0` | 12.07s | 23.51s | 35.53s | 46.93s | `-11.41s` | **WIN (faster T)** |
| `set_000230.json` | 40 | 7 | **6** | 6 | 6 | `+0` | `+0` | 2.12s | 2.38s | 9.83s | 10.50s | `-0.67s` | **WIN (faster T)** |
| `set_000268.json` | 26 | 19 | **15** | 15 | 15 | `+0` | `+0` | 6.52s | 7.21s | 29.30s | 15.47s | `+13.83s` | TIE N (slower T) |
| `set_000294.json` | 32 | 9 | **8** | 8 | 8 | `+0` | `+0` | 2.33s | 2.03s | 8.91s | 10.17s | `-1.26s` | **WIN (faster T)** |
| `set_000322.json` | 33 | 13 | **11** | 11 | 11 | `+0` | `+0` | 1.06s | 1.18s | 19.62s | 15.29s | `+4.34s` | TIE N (slower T) |
| `set_000339.json` | 14 | 32 | **25** | 25 | 25 | `+0` | `+0` | 7.51s | 10.62s | 42.46s | 108.60s | `-66.14s` | **WIN (faster T)** |
| `set_000374.json` | 22 | 21 | **17** | 17 | 17 | `+0` | `+0` | 6.29s | 6.70s | 17.01s | 14.91s | `+2.10s` | TIE N (slower T) |
| `set_000483.json` | 16 | 26 | **22** | 21 | 21 | `+1` | `-333,884` | 6.96s | 9.56s | 16.38s | 98.15s | `-81.77s` | **WIN (+N)** |
| `set_000493.json` | 32 | 7 | **6** | 6 | 6 | `+0` | `+0` | 2.09s | 1.50s | 9.33s | 9.62s | `-0.28s` | **WIN (faster T)** |
| `set_000511.json` | 36 | 33 | **29** | 29 | 29 | `+0` | `+0` | 11.80s | 14.68s | 34.16s | 108.62s | `-74.46s` | **WIN (faster T)** |
| `set_000515.json` | 23 | 11 | **10** | 10 | 9 | `+1` | `-755,928` | 3.46s | 0.35s | 9.64s | 15.75s | `-6.11s` | **WIN (+N)** |
| `set_000536.json` | 37 | 6 | **5** | 5 | 5 | `+0` | `+0` | 0.40s | 0.46s | 7.82s | 9.44s | `-1.61s` | **WIN (faster T)** |
| `set_000537.json` | 28 | 9 | **8** | 8 | 8 | `+0` | `+0` | 2.32s | 2.08s | 8.27s | 10.21s | `-1.94s` | **WIN (faster T)** |
| `set_000549.json` | 32 | 11 | **9** | 9 | 9 | `+0` | `+0` | 3.28s | 3.17s | 17.79s | 11.39s | `+6.39s` | TIE N (slower T) |
| `set_000563.json` | 31 | 6 | **5** | 5 | 5 | `+0` | `+0` | 2.15s | 1.83s | 7.95s | 10.05s | `-2.09s` | **WIN (faster T)** |
| `set_000622.json` | 38 | 7 | **6** | 6 | 6 | `+0` | `+0` | 0.42s | 0.51s | 8.19s | 9.44s | `-1.26s` | **WIN (faster T)** |
| `set_000628.json` | 22 | 13 | **10** | 10 | 10 | `+0` | `+0` | 2.89s | 6.57s | 11.95s | 20.72s | `-8.77s` | **WIN (faster T)** |
| `set_000659.json` | 32 | 7 | **5** | 5 | 5 | `+0` | `+0` | 0.19s | 0.29s | 10.64s | 9.20s | `+1.43s` | TIE N (slower T) |
| `set_000749.json` | 34 | 41 | **36** | 36 | 36 | `+0` | `+0` | 9.82s | 12.01s | 26.90s | 59.55s | `-32.65s` | **WIN (faster T)** |
| `set_000755.json` | 18 | 38 | **33** | 33 | 32 | `+1` | `-232,297` | 9.88s | 10.49s | 24.83s | 18.98s | `+5.85s` | **WIN (+N)** |
| `set_000791.json` | 37 | 8 | **7** | 7 | 7 | `+0` | `+0` | 2.34s | 40.47s | 8.82s | 48.67s | `-39.85s` | **WIN (faster T)** |
| `set_000796.json` | 22 | 13 | **11** | 11 | 11 | `+0` | `+0` | 4.30s | 7.58s | 10.82s | 15.78s | `-4.95s` | **WIN (faster T)** |
| `set_000807.json` | 34 | 9 | **8** | 7 | 7 | `+1` | `-929,144` | 5.22s | 1.44s | 11.70s | 11.99s | `-0.30s` | **WIN (+N)** |
| `set_000823.json` | 29 | 39 | **33** | 33 | 33 | `+0` | `+0` | 9.15s | 16.24s | 31.95s | 39.35s | `-7.40s` | **WIN (faster T)** |
| `set_000881.json` | 34 | 40 | **35** | 35 | 34 | `+1` | `-214,993` | 9.64s | 11.16s | 25.75s | 66.62s | `-40.86s` | **WIN (+N)** |
| `set_000902.json` | 28 | 18 | **15** | 15 | 15 | `+0` | `+0` | 6.92s | 7.10s | 16.48s | 15.38s | `+1.10s` | TIE N (slower T) |
| `set_000926.json` | 34 | 38 | **34** | 34 | 34 | `+0` | `+0` | 15.87s | 21.58s | 33.38s | 31.60s | `+1.77s` | TIE N (slower T) |
| `set_000936.json` | 40 | 12 | **10** | 10 | 10 | `+0` | `+0` | 0.85s | 0.45s | 13.75s | 14.57s | `-0.82s` | **WIN (faster T)** |
| `set_000948.json` | 31 | 7 | **6** | 6 | 6 | `+0` | `+0` | 2.44s | 16.82s | 8.14s | 24.97s | `-16.83s` | **WIN (faster T)** |
