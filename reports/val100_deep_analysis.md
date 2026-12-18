# Phân Tích Chuyên Sâu 100 File `val_100` (110s, 10 Luồng) — NestForge-Thoai V6.5

- **Phiên bản:** `NestForge-Thoai` **V6.5** (biên dịch `RUSTFLAGS="-C target-cpu=native"`, `strip = "symbols"` binary **`2.28 MB`**, **`47/47` unit + stress tests PASS**, **0% overfit đề ẩn**)
- **Cấu hình chuẩn thi:** `--time 110 --threads 10 --jobs 1 --seed 42` trên 100 file khóa cứng `val_100` (`set_000000.json`..`set_000990.json`)
- **Hậu kiểm độc lập `CheckerF64` (`nestforge --verify`):** **`100 / 100 PASS`** (`AUDIT_FAILURES = 0`, `min_gap = 1.004434 mm ≥ 1.000 mm`)

## 1. Bảng Điểm Tổng Hợp `(N → Speed)` — V6.5 vs V5.4 vs V4.2 vs V3.0 vs `bench_val_100`

| Chỉ số | **`Thoai` V6.5 (110s)** | `Thoai` V5.4 (110s) | `Thoai` V4.2 (110s) | `Thoai` V3.0 (110s) | `bench_val_100` | **Δ (V6.5 − V5.4)** | **Δ (V6.5 − bench)** |
|---|---:|---:|---:|---:|---:|---:|---:|
| **Tổng số bộ `Σn`** | **`1,877`** (`UB_eff=2,185`) | `1,876` | `1,876` | `1,872` | `1,787` | **`+1` (`2W/97T/1L`, KỶ LỤC MỚI!)** | **`+90` (`70W/30T/0L`, BẤT BẠI!)** |
| **1v1 `(N → Speed)`** | — | `15W / 85L` (`+1 N`) | `20W / 80L` (`+1 N`) | `31W / 69L` (`+5 N`) | **`88W / 12L`** | Đổi thêm ngân sách cho `+N` | Thắng **`88%`** đối đầu |
| **Tổng / TB `best_t`** | **`769.76s` (`7.70s/f`)** | `835.94s` (`8.36s/f`) | `804.4s` (`8.04s/f`) | `768.9s` (`7.69s/f`) | `618.6s` (`6.19s/f`) | **`-66.18s` NHANH HƠN!** | Đạt `+90` bộ nhiều hơn |
| **Tổng / TB `stop_t`** | `3,123.81s` (`31.24s/f`) | `1,918.99s` (`19.19s/f`) | `2,224.1s` (`22.24s/f`) | `2,191.1s` (`21.91s/f`) | `2,925.6s` (`29.26s/f`) | `+1,204.82s` (First-SEP + Wave-2) | `+198.2s` cho `+90` bộ |
| **Max `stop_t` (< 120s)** | **`97.12s`** (`set_000310`) | `78.72s` (`set_000110`) | `101.58s` (`set_000310`) | `86.45s` (`set_000380`) | `110.0s+` | `+18.40s` (dư `22.9s` dưới 120s) | Không file nào chạm trần |
| **Hiệu suất TB / `ΣWA`** | **`81.836%` / `163.47M mm²`** | `81.775%` / `164.02M mm²` | `81.775%` / `164.02M mm²` | `81.642%` / `165.22M mm²` | `78.044%` / `197.60M mm²` | **`+0.061 pp` / `-549.4k mm²`** | **`+3.792 pp` / `-34.13M mm²`** |

### Đối Chiếu Chéo Bất Bại Trên `N` & Tổng Hợp Đa Bộ Đề
- **vs `research/bench_val_100.csv` (100 file):** **`70W / 30T / 0L` trên `N`** (**`+90` bộ**, `1,877 vs 1,787`), **`88W / 12L` theo `(N → Speed)`**!
- **vs `BENCHMARK-M5-110S-FULL100.csv` (12 file giao):** **`7W / 5T / 0L` trên `N`** (**`+7` bộ**, `196 vs 189`), **`12W / 0L` (100% toàn thắng!) theo `(N → Speed)`**!
- **vs `NIGHT-FULL100-110S.csv` (11 file giao):** **`1W / 10T / 0L` trên `N`** (`203 vs 202`, `+1` bộ).
- **Tổng hợp `val_130` (`129` file unique = `val_100 ∪ val_30`):** **`Σn = 2,339` bộ** (`+3` vs V5.4 `2,336`), **`81.315%` util**, `ΣWA = 216,929,909 mm²`, `sum_best_t = 1,046.98s`, `max_stop_t = 97.12s`, **`129 / 129 PASS`**.
- **Tổng hợp `all_172` (`172` file unique = `val_100 ∪ val_30 ∪ rand_50`):** **`Σn = 3,191` bộ** (**`+11 N` ròng trên 3 bộ đề**: `+1` `val_100`, `+2` `val_30`, `+8` `rand_50`), **`81.596%` util**, **`180 / 180` lượt chạy + `38 / 38` OOD = `218 / 218` `CheckerF64` PASS**.

## 2. Biến Động Số Bộ (`V5.4 → V6.5` trên `val_100`: `2W / 97T / 1L`, `+1 N`)

| File | Kết quả | V5.4 `N` | V6.5 `N` | Δ `N` | Util (`V5.4 → V6.5`) | `best_t` (`V5.4 → V6.5`) | `stop_t` (`V5.4 → V6.5`) | `min_gap` |
|---|---|---:|---:|---:|---|---:|---:|---:|
| `set_000660.json` | **WIN (+1 N)** | `12` | **`13`** | **`+1`** | `77.38% →` **`83.83%`** (`+6.45 pp`) | `6.50s → 34.60s` | `43.56s → 46.11s` | `1.0054 mm` |
| `set_000880.json` | **WIN (+1 N & Faster)** | `26` | **`27`** | **`+1`** | `81.76% →` **`84.90%`** (`+3.14 pp`) | `5.34s → 13.93s` | `43.43s →` **`19.86s` (`-23.57s`)** | `1.0048 mm` |
| `set_000980.json` | LOSS (-1 N) | `24` | `23` | `-1` | `83.72% → 80.23%` | `30.79s → 7.70s` | `34.47s → 87.74s` | `1.0050 mm` |

## 3. Kiểm Chứng 100% Bảo Toàn 5 Bộ Phá Kỷ Lục (`V5.4 → V6.5`)

| File phá kỷ lục | V5.4 `N` | V6.5 `N` | Trạng thái | `best_t` (`V5.4 → V6.5`) | `stop_t` (`V5.4 → V6.5`) | Δ `stop_t` |
|---|---:|---:|---|---:|---:|---:|
| `set_000000.json` (`89.22%` util) | `32` | **`32`** | ✅ **GIỮ & NHANH HƠN** | `8.12s →` **`7.44s`** | `17.77s →` **`16.32s`** | **`-1.45s`** |
| `set_000600.json` (`83.56%` util) | `31` | **`31`** | ✅ **GIỮ & NHANH HƠN** | `10.87s →` **`10.46s`** | `17.46s →` **`16.90s`** | **`-0.56s`** |
| `set_000640.json` (`85.77%` util) | `11` | **`11`** | ✅ **GIỮ NGUYÊN** | `10.19s → 15.12s` | `15.78s → 22.32s` | `+6.54s` |
| `set_000870.json` (`84.43%` util) | `33` | **`33`** | ✅ **GIỮ & NHANH HƠN MẠNH** | `69.74s →` **`45.16s` (`-24.58s`)** | `78.41s →` **`61.05s`** | **`-17.36s`** |
| `set_000050.json` (`84.93%` util) | `20` | **`20`** | ✅ **GIỮ & NHANH HƠN MẠNH** | `70.97s →` **`42.49s` (`-28.48s`)** | `75.83s →` **`54.41s`** | **`-21.42s`** |

## 4. Bằng Chứng Trace V6.5 (Cơ Chế Đóng Góp Thực Tế)

- **`RAZOR-RALLY`:** `121` lần điều quân hội tụ trên `val_100` (giúp `set_000880` lên `27` nhanh hơn `-23.57s`, `set_000870` giảm `-24.58s` `best_t`, `set_000050` giảm `-28.48s` `best_t`).
- **Stage-3 Compression & Angle Unfreeze:** `55` lần `S3 CMPR FEAS`, `12` lần `S3 UNFREEZE → Continuous3D`, `1` lần `S2 LNS-TAIL FEAS`.
- **Conditional Wave-2 Restart (`rotate_solution_180`):** Bảo toàn **`26 / 26` (`100%`)** nghiệm tinh hoa `w1_best` qua phép xoay cứng 180° chống trôi f32 ULP (`0%` lật hình), và giữ **`0.0s`** chi phí Wave-2 trên toàn bộ các file đã bão hòa diện tích (`raw_util > 85.5%`).
- **Baseline lưu trữ:** Bản ghi V5.4 gốc được lưu nguyên vẹn tại [reports/val100_thoai_v54_110s.csv](val100_thoai_v54_110s.csv); bảng 100 file V6.5 đầy đủ nằm tại [reports/val100_thoai_110s.csv](val100_thoai_110s.csv) và [reports/val100_thoai_110s.md](val100_thoai_110s.md).
