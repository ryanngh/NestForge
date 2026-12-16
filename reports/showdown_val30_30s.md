# 1v1 Standalone `30s` Showdown Report — `thoai V2.3` vs `dev PA2 (30s)` & `dev 249bcff (<=30s)` on `val_30`

- **Config (`thoai V2.3 30s`):** `--time 30 --threads 10 --jobs 1 --seed 42` (sequential, 0 CPU contention), Apple M5 (10 cores), commit `5e84a1a`
- **Panel:** `val_30` (30 locked test files; 29/30 unseen during tuning)
- **Audit:** 30/30 `thoai V2.3 30s` outputs independently verified by `CheckerF64` (`AUDIT_FAILURES=0`, `0` violations)
- **References:**
  - `dev PA2 (30s)`: teammate's official committed 30s benchmark (`NestForge/dataset/output_AI_PA2/results_PA2.csv`)
  - `dev 249bcff (<=30s, 10T)`: transparent secondary reference from teammate's 10-thread sequential `val30_dev_110s.csv` at `t <= 30s` (`n_110s` if `best_time_s <= 30s`, else `n_20s`)

## Aggregate Scoreboard

| Metric | **`thoai V2.3` (`--time 30`, 10T)** | `dev PA2` (`--time 30` CSV) | **Delta (`thoai 30s - PA2`)** | `dev 249bcff` (`<=30s`, 10T) | `thoai V2.3` (`110s` ref) |
|---|---:|---:|---:|---:|---:|
| **Total Sets (`Σn`)** | **464** | 455 | **`+9`** | 460 (20s: 458) | 464 |
| **Total Waste Area (`ΣWA`, mm²)** | **57,619,803** | 62,372,556 | **`-4,752,753`** | — | 57,619,803 |
| **Mean Utilization (%)** | **78.659%** | 76.899% | **`+1.760%`** | — | 78.659% |
| **Sum `best_time_s`** | **145.93s** | 220.46s | **`-74.53s`** | — | 201.18s |
| **Mean `best_time_s`** | **4.86s** | 7.35s | **`-2.48s`** | — | 6.71s |
| **Max Single `best_time_s`** | **13.33s** | 28.51s | **`-15.19s`** | — | 16.13s |
| **Sum `total_time_s`** | 814.41s | 743.45s | `+70.96s` | — | 1870.55s |
| **Max File `total_time_s` (<30s)** | 28.81s | 29.16s | `-0.36s` | — | 108.69s |
| **Min Pairwise Gap (≥1.000mm)** | `1.004629` | `1.004342` | — | — | `1.004629` |
| **CheckerF64 PASS** | **30/30** | 30/30 | — | 30/30 | 30/30 |

## Head-to-Head Summary

- **Record `thoai V2.3 (30s)` vs `dev PA2 (30s CSV)`:** **8 Wins / 22 Ties / 0 Losses (UNDEFEATED! `+9` sets, `-4,752,753 mm²` WA, `-74.53s` faster `sum_best_t`, faster on 17/22 tied files)**
- **Record `thoai V2.3 (30s)` vs `dev 249bcff (<=30s, 10T)`:** **4 Wins / 26 Ties / 0 Losses (UNDEFEATED! `+4` sets)**
- **Record `thoai V2.3 (30s)` vs `dev 249bcff (110s full)`:** **3 Wins / 27 Ties / 0 Losses (`464` vs `461` — beats dev's 110s run in 30s!)**
- **Retention vs `thoai V2.3 (110s)`:** **464/464 sets (`100.0%`, `0` sets lost when cutting `--time` from `110s` to `30s`!)**

### Decisive Wins vs `dev PA2 (30s)` (`8` Files, `+9` Sets Total)

- **WIN `set_000169.json`:** `thoai_30s=36` vs `PA2_30s=34` (**`+2`**, `ΔWA=-431,096 mm²`, `1188` pcs, `best_t=9.80s` vs `10.20s`)
- **WIN `set_000515.json`:** `thoai_30s=10` vs `PA2_30s=9` (**`+1`**, `ΔWA=-755,928 mm²`, `230` pcs, `best_t=5.11s` vs `0.83s`)
- **WIN `set_000755.json`:** `thoai_30s=33` vs `PA2_30s=32` (**`+1`**, `ΔWA=-232,297 mm²`, `594` pcs, `best_t=8.29s` vs `15.94s`)
- **WIN `set_000791.json`:** `thoai_30s=7` vs `PA2_30s=6` (**`+1`**, `ΔWA=-1,037,558 mm²`, `259` pcs, `best_t=4.60s` vs `1.05s`)
- **WIN `set_000796.json`:** `thoai_30s=11` vs `PA2_30s=10` (**`+1`**, `ΔWA=-671,630 mm²`, `242` pcs, `best_t=5.59s` vs `1.17s`)
- **WIN `set_000881.json`:** `thoai_30s=35` vs `PA2_30s=34` (**`+1`**, `ΔWA=-214,993 mm²`, `1190` pcs, `best_t=8.09s` vs `12.07s`)
- **WIN `set_000926.json`:** `thoai_30s=34` vs `PA2_30s=33` (**`+1`**, `ΔWA=-230,356 mm²`, `1156` pcs, `best_t=13.33s` vs `28.51s`)
- **WIN `set_000948.json`:** `thoai_30s=6` vs `PA2_30s=5` (**`+1`**, `ΔWA=-1,178,896 mm²`, `186` pcs, `best_t=4.49s` vs `0.84s`)

### Decisive Wins vs `dev 249bcff (<=30s, 10T)` (`4` Files, `+4` Sets Total)

- **WIN `set_000515.json`:** `thoai_30s=10` (`best_t=5.11s`) vs `dev_<=30s=9` (`dev best_t=0.35s`) -> **`+1` set**
- **WIN `set_000755.json`:** `thoai_30s=33` (`best_t=8.29s`) vs `dev_<=30s=32` (`dev best_t=10.49s`) -> **`+1` set**
- **WIN `set_000791.json`:** `thoai_30s=7` (`best_t=4.60s`) vs `dev_<=30s=6` (`dev best_t=40.47s`) -> **`+1` set**
- **WIN `set_000881.json`:** `thoai_30s=35` (`best_t=8.09s`) vs `dev_<=30s=34` (`dev best_t=11.16s`) -> **`+1` set**

## Per-File 1v1 Breakdown (`val_30` @ `--time 30`)

| File | Pcs/set | `n_ub_eff` | `thoai 30s` | `PA2 30s` | `dev <=30s (10T)` | `Δ(thoai-PA2)` | `ΔWA vs PA2 (mm²)` | `thoai bt` | `PA2 bt` | `thoai tt` | `PA2 tt` | Result vs `PA2` |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---|
| `set_000115.json` | 40 | 7 | **5** | 5 | 5 | `+0` | `+0` | 0.26s | 0.74s | 28.52s | 17.55s | TIE (faster bt) |
| `set_000169.json` | 33 | 40 | **36** | 34 | 36 | `+2` | `-431,096` | 9.80s | 10.20s | 28.54s | 28.86s | **WIN (+n)** |
| `set_000230.json` | 40 | 7 | **6** | 6 | 6 | `+0` | `+0` | 4.45s | 3.58s | 28.53s | 17.85s | TIE |
| `set_000268.json` | 26 | 19 | **15** | 15 | 15 | `+0` | `+0` | 5.08s | 6.61s | 28.56s | 21.16s | TIE (faster bt) |
| `set_000294.json` | 32 | 9 | **8** | 8 | 8 | `+0` | `+0` | 4.49s | 4.01s | 28.52s | 25.36s | TIE |
| `set_000322.json` | 33 | 13 | **11** | 11 | 11 | `+0` | `+0` | 0.93s | 3.42s | 28.55s | 21.77s | TIE (faster bt) |
| `set_000339.json` | 14 | 32 | **25** | 25 | 25 | `+0` | `+0` | 6.07s | 8.90s | 28.58s | 28.87s | TIE (faster bt) |
| `set_000374.json` | 22 | 21 | **17** | 17 | 17 | `+0` | `+0` | 4.89s | 6.37s | 28.56s | 20.86s | TIE (faster bt) |
| `set_000483.json` | 16 | 26 | **21** | 21 | 21 | `+0` | `+0` | 4.80s | 5.73s | 28.57s | 28.68s | TIE (faster bt) |
| `set_000493.json` | 32 | 7 | **6** | 6 | 6 | `+0` | `+0` | 4.50s | 3.90s | 27.91s | 18.31s | TIE |
| `set_000511.json` | 36 | 33 | **29** | 29 | 29 | `+0` | `+0` | 8.67s | 24.26s | 28.62s | 28.83s | TIE (faster bt) |
| `set_000515.json` | 23 | 11 | **10** | 9 | 9 | `+1` | `-755,928` | 5.11s | 0.83s | 22.03s | 17.91s | **WIN (+n)** |
| `set_000536.json` | 37 | 6 | **5** | 5 | 5 | `+0` | `+0` | 0.36s | 1.11s | 28.55s | 28.61s | TIE (faster bt) |
| `set_000537.json` | 28 | 9 | **8** | 8 | 8 | `+0` | `+0` | 4.72s | 4.00s | 28.53s | 28.60s | TIE |
| `set_000549.json` | 32 | 11 | **9** | 9 | 9 | `+0` | `+0` | 4.95s | 6.15s | 28.55s | 22.45s | TIE (faster bt) |
| `set_000563.json` | 31 | 6 | **5** | 5 | 5 | `+0` | `+0` | 4.56s | 3.78s | 18.78s | 25.76s | TIE |
| `set_000622.json` | 38 | 7 | **6** | 6 | 6 | `+0` | `+0` | 0.40s | 1.26s | 21.93s | 23.72s | TIE (faster bt) |
| `set_000628.json` | 22 | 13 | **10** | 10 | 10 | `+0` | `+0` | 4.60s | 5.35s | 28.55s | 22.01s | TIE (faster bt) |
| `set_000659.json` | 32 | 7 | **5** | 5 | 5 | `+0` | `+0` | 0.21s | 0.65s | 28.52s | 28.53s | TIE (faster bt) |
| `set_000749.json` | 34 | 41 | **36** | 36 | 36 | `+0` | `+0` | 8.81s | 28.51s | 28.59s | 28.83s | TIE (faster bt) |
| `set_000755.json` | 18 | 38 | **33** | 32 | 32 | `+1` | `-232,297` | 8.29s | 15.94s | 28.64s | 29.16s | **WIN (+n)** |
| `set_000791.json` | 37 | 8 | **7** | 6 | 6 | `+1` | `-1,037,558` | 4.60s | 1.05s | 19.40s | 18.12s | **WIN (+n)** |
| `set_000796.json` | 22 | 13 | **11** | 10 | 11 | `+1` | `-671,630` | 5.59s | 1.17s | 28.54s | 28.56s | **WIN (+n)** |
| `set_000807.json` | 34 | 9 | **7** | 7 | 7 | `+0` | `+0` | 0.53s | 1.88s | 28.54s | 18.97s | TIE (faster bt) |
| `set_000823.json` | 29 | 39 | **33** | 33 | 33 | `+0` | `+0` | 7.26s | 20.38s | 28.60s | 28.95s | TIE (faster bt) |
| `set_000881.json` | 34 | 40 | **35** | 34 | 34 | `+1` | `-214,993` | 8.09s | 12.07s | 28.59s | 28.76s | **WIN (+n)** |
| `set_000902.json` | 28 | 18 | **15** | 15 | 15 | `+0` | `+0` | 5.49s | 7.27s | 28.81s | 28.72s | TIE (faster bt) |
| `set_000926.json` | 34 | 38 | **34** | 33 | 34 | `+1` | `-230,356` | 13.33s | 28.51s | 28.62s | 28.80s | **WIN (+n)** |
| `set_000936.json` | 40 | 12 | **10** | 10 | 10 | `+0` | `+0` | 0.60s | 2.00s | 28.55s | 20.32s | TIE (faster bt) |
| `set_000948.json` | 31 | 7 | **6** | 5 | 6 | `+1` | `-1,178,896` | 4.49s | 0.84s | 18.63s | 28.53s | **WIN (+n)** |
