# Phân Tích Chuyên Sâu 100 File `val_100` (110s, 10 Luồng) — NestForge-Thoai V5.4

- **Phiên bản:** `NestForge-Thoai` **V5.4** (biên dịch `RUSTFLAGS="-C target-cpu=native"`, `strip = "symbols"` binary **`2.2 MB`**, **`39/39` unit + stress tests PASS**, **0% overfit đề ẩn**)
- **Cấu hình chuẩn thi:** `--time 110 --threads 10 --jobs 1 --seed 42` trên 100 file khóa cứng `val_100` (`set_000000.json`..`set_000990.json`)
- **Hậu kiểm độc lập `CheckerF64` (`nestforge verify`):** **`100 / 100 PASS`** (`AUDIT_FAILURES = 0`, `min_gap = 1.004320 mm ≥ 1.000 mm`)

## 1. Bảng Điểm Tổng Hợp `(N → Speed)` — V5.4 vs V4.2 vs V3.0 vs `bench_val_100`

| Chỉ số | **`Thoai` V5.4 (110s)** | `Thoai` V4.2 (110s) | `Thoai` V3.0 (110s) | `bench_val_100` | **Δ (V5.4 − V4.2)** | **Δ (V5.4 − bench)** |
|---|---:|---:|---:|---:|---:|---:|
| **Tổng số bộ `Σn`** | **`1,876`** (`UB_eff=2,185`) | `1,876` | `1,872` | `1,787` | **`0` (`0` mất bộ, 100% giữ kỷ lục!)** | **`+89` (`69W/31T/0L`, BẤT BẠI!)** |
| **1v1 `(N → Speed)`** | — | **`59W / 41L`** | **`77W / 23L`** | **`95W / 5L`** | Nhanh hơn **`59/100` file** | Thắng **`95%`** đối đầu |
| **Tổng / TB `stop_t`** | **`1,919.0s` (`19.19s/f`)** | `2,224.1s` (`22.24s/f`) | `2,191.1s` (`21.91s/f`) | `2,925.6s` (`29.26s/f`) | **`-305.1s` (`-13.7%`!)** | **`-1,006.6s` (`-34.4%`!)** |
| **Max `stop_t` (< 120s)** | **`78.72s`** (`set_000110`) | `101.58s` (`set_000310`) | `86.45s` (`set_000380`) | `110.0s+` | **`-22.86s`!** | Dư **`41.3s`** dưới trần 120s |
| **Đuôi chờ `stop_t − best_t`** | **TB `10.83s` / TV `7.68s`** (`75/100 ≤ 10s`) | TB `14.20s` / TV `8.31s` (`58/100 ≤ 10s`) | TB `14.22s` / TV `11.09s` | TB `23.07s` | **`-3.37s/f` (`-23.7%` đuôi chết!)** | **`-12.24s/f` (`-53.1%`)** |
| **Tổng / TB `best_t`** | `835.9s` (`8.36s/f`) | `804.4s` (`8.04s/f`) | `768.9s` (`7.69s/f`) | `618.6s` (`6.19s/f`) | `+31.6s` | Đạt `+89` bộ nhiều hơn |
| **Hiệu suất TB / `ΣWA`** | **`81.775%` / `164.02M mm²`** | `81.775%` / `164.02M mm²` | `81.642%` / `165.22M mm²` | `78.044%` / `197.60M mm²` | `0.00 mm²` | **`+3.731 pp` / `-33.58M mm²`** |

### Đối Chiếu Chéo Bất Bại & Tổ Hợp `val_130` (`129` file khóa cứng)
- **vs `research/bench_val_100.csv` (100 file):** **`95W / 5L` theo `(N → Speed)`**, **`69W / 31T / 0L` trên `N`** (`+89` bộ, `-1,006.6s` nhanh hơn!).
- **vs `BENCHMARK-M5-110S-FULL100.csv` (12 file giao):** **`11W / 1L` theo `(N → Speed)`**, **`6W / 6T / 0L` trên `N`** (`195 vs 189`, `+6` bộ).
- **vs `NIGHT-FULL100-110S.csv` (11 file giao):** **`2W / 9T / 0L` trên `N`** (`204 vs 202`, `+2` bộ).
- **Tổng hợp `val_130` (`129` file unique = `val_100 ∪ val_30`):** **`Σn = 2,336` bộ**, **`81.184%` util**, `sum_stop_t = 2,423.44s` (`18.79s/f`, **`-345.45s` nhanh hơn V4.2**), `max_stop_t = 79.77s`, **`129 / 129 PASS`** (`0` vi phạm).

## 2. Kiểm Chứng 100% Bảo Toàn 5 Bộ Phá Kỷ Lục (`V4.2 → V5.4`)

| File phá kỷ lục | V4.2 `N` | V5.4 `N` | Trạng thái kỷ lục | `best_t` (V4.2 → V5.4) | `stop_t` (V4.2 → V5.4) | Δ `stop_t` |
|---|---:|---:|---|---:|---:|---:|
| `set_000000.json` (`89.22%` util) | `32` | **`32`** | ✅ **GIỮ NGUYÊN** | `47.02s →` **`8.12s`** (`5.8×`) | `62.77s →` **`17.77s`** | **`-45.01s`** |
| `set_000600.json` (xóa 1L duy nhất) | `31` | **`31`** | ✅ **GIỮ NGUYÊN** | `29.17s →` **`10.87s`** (`2.7×`) | `35.96s →` **`17.46s`** | **`-18.50s`** |
| `set_000640.json` (`85.77%` util) | `11` | **`11`** | ✅ **GIỮ NGUYÊN** | `18.43s →` **`10.19s`** (`1.8×`) | `24.23s →` **`15.78s`** | **`-8.45s`** |
| `set_000870.json` (`84.43%` util) | `33` | **`33`** | ✅ **GIỮ NGUYÊN** | `66.48s → 69.74s` | `75.21s → 78.41s` | `+3.20s` |
| `set_000050.json` (`84.93%` util) | `20` | **`20`** | ✅ **GIỮ NGUYÊN** | `23.11s → 70.97s` | `27.91s → 75.83s` | `+47.92s` |

## 3. Phân Bố Cắt Sớm `BAIL-TRAJ` V5.4 & Top 10 File Cắt Ngọt Nhất

- **Phân bố kích hoạt `BAIL` trên 100 file V5.4:** `Z2-FLAT` = **32**, `Z3-FLAT` = **25**, `Z1-FLAT` = **9**, `Z0-HOPELESS` = **8**, `Z3-HIGH-JAM` = **8**, `Z3-JAM` = **6**, `Z1-STALL` = **5**, `Z2-STALL` = **4**, `Z4-RAZOR` = **3**.
- **`82 / 100` file** dừng dứt khoát nhờ phát hiện quỹ đạo phẳng / nghẽn cao (`Z0/Z1/Z2/Z3-FLAT` + `Z3-HIGH-JAM`), đẩy **`75 / 100` file** xuống đuôi chờ `≤ 10s`!

| # | File | `N` | `stop_t` V4.2 | `stop_t` V5.4 | Tiết kiệm `Δstop_t` |
|---:|---|---:|---:|---:|---:|
| 1 | `set_000380.json` | `11` | `81.02s` | **`23.52s`** | **`-57.50s`** |
| 2 | `set_000310.json` | `7` | `101.58s` | **`51.06s`** | **`-50.51s`** |
| 3 | `set_000970.json` | `19` | `64.67s` | **`18.47s`** | **`-46.20s`** |
| 4 | `set_000000.json` | **`32`** | `62.77s` | **`17.77s`** | **`-45.01s`** |
| 5 | `set_000590.json` | `14` | `38.94s` | **`19.14s`** | **`-19.80s`** |
| 6 | `set_000110.json` | `17` | `97.30s` | **`78.72s`** | **`-18.58s`** |
| 7 | `set_000600.json` | **`31`** | `35.96s` | **`17.46s`** | **`-18.50s`** |
| 8 | `set_000880.json` | `26` | `60.16s` | **`43.43s`** | **`-16.73s`** |
| 9 | `set_000430.json` | `15` | `26.24s` | **`13.01s`** | **`-13.22s`** |
| 10 | `set_000990.json` | `15` | `26.10s` | **`13.58s`** | **`-12.52s`** |
