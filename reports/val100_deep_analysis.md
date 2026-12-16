# Phân Tích Chuyên Sâu 100 File `val_100` (110s, 10 Luồng) — NestForge-Thoai V4.2

- **Phiên bản:** `NestForge-Thoai` **V4.2** (biên dịch `RUSTFLAGS="-C target-cpu=native"`, **0% overfit đề ẩn**)
- **Cấu hình chuẩn thi:** `--time 110 --threads 10 --jobs 1 --seed 42` trên 100 file khóa cứng `val_100` (`set_000000.json`..`set_000990.json`)
- **Hậu kiểm độc lập `CheckerF64` (`nestforge verify`):** **`100 / 100 PASS`** (`AUDIT_FAILURES = 0`, `min_gap = 1.004283 mm ≥ 1.000 mm`)

## 1. Bảng Điểm Tổng Hợp V4.2 vs V3.0 vs `bench_val_100`

| Chỉ số | **`Thoai` V4.2 (110s)** | `Thoai` V3.0 (110s) | `bench_val_100` | **Δ (V4.2 − V3.0)** | **Δ (V4.2 − bench)** |
|---|---:|---:|---:|---:|---:|
| **Tổng số bộ `Σn`** | **`1876`** (`UB_eff=2185`) | `1872` | `1787` | **`+4` (`5W/94T/1L`)** | **`+89` (`69W/31T/0L`)** |
| **Anytime (`LBF → 20s → 60s → 110s`)** | **`1712 → 1871 → 1875 → 1876`** | `1712 → 1867 → 1871 → 1872` | `1712 → 1783 → 1787 → 1787` | **`+4` ngay ở mốc `20s`** | **`99.73%` xong `≤ 20s`** |
| **Hiệu suất TB (`Mean Util`)** | **`81.775%`** | `81.642%` | `78.044%` | **`+0.133 pp`** | **`+3.731 pp`** |
| **Tổng Waste Area `ΣWA`** | **`164,023,774.59 mm²`** | `165,223,342.44 mm²` | `197,604,179.32 mm²` | **`-1,199,567.85 mm²`** | **`-33,580,404.73 mm²`** |
| **Tổng / TB `best_t`** | **`804.4s` (`8.04s/f`)** | `768.9s` (`7.69s/f`) | `618.6s` (`6.19s/f`) | `+35.5s` | Đạt `+89` bộ nhiều hơn |
| **Tổng / TB / Max `stop_t`** | **`2224.1s` (`22.24s/f`, max `101.58s`)** | `2191.1s` (`21.91s/f`, max `86.45s`) | `2,925.6s` (`29.26s`) | Nhanh hơn trên **`66/100` file** | **`-701.5s` (`-24.0%`)** |

### Đối Chiếu Chéo Bất Bại Trên Mọi Tập Giao & Tổ Hợp `val_130` (`129` file khóa cứng)
- **vs `research/bench_val_100.csv` (100 file):** **`1,876` vs `1,787` (`+89` bộ, `69W / 31T / 0L` — BẤT BẠI 100%, đã xóa hoàn toàn trận thua duy nhất `set_000600`)**.
- **vs `NIGHT-FULL100-110S.csv` (`dev d5813bc`, `11` file chung):** **`204` vs `202` (`+2` bộ, `2W / 9T / 0L`)**.
- **vs `BENCHMARK-M5-110S-FULL100.csv` (`12` file chung):** **`195` vs `189` (`+6` bộ, `6W / 6T / 0L` — tăng từ `+4` lên `+6` bộ!)**.
- **Tổng hợp `val_130` (`129` file test khóa cứng = `val_100 ∪ val_30`):** **`Σn = 2336` bộ**, **`Mean Util = 81.184%`**, `ΣWA = 218,449,469 mm²`, `sum_best_t = 949.10s` (`7.36s/f`), `sum_total_t = 2768.89s` (`21.46s/f`), **`129 / 129 PASS`**.

## 2. Chi Tiết 6 File Thay Đổi Điểm Số (V3.0 → V4.2: `5W / 94T / 1L`, `+4` Bộ Ròng)

| File | `V3.0 n` | `V4.2 n` | `Δn` | `Util` (V3.0 → V4.2) | `best_t` (V3.0 → V4.2) | `tot_t` (V3.0 → V4.2) | Cơ chế V4.2 kích hoạt |
|---|---:|---:|---:|---|---:|---:|---|
| `set_000000.json` | `31` | **`32`** | **`+1`** | `86.43% → 89.22%` | `5.04s → 47.02s` | `30.07s → 62.77s` | Mở khóa `repack_tail_blf` + Cavity-Guided + Z4-RAZOR patience (`89.22%` util!) |
| `set_000050.json` | `19` | **`20`** | **`+1`** | `80.68% → 84.93%` | `5.72s → 23.11s` | `32.40s → 27.91s` | Cavity-Guided GLS + Adaptive `min_imprv` + nhanh hơn V3.0 (`-4.5s`) |
| `set_000380.json` | `12` | **`11`** | **`-1`** | `81.08% → 74.33%` | `80.50s → 0.39s` | `86.45s → 81.02s` | Biên ngẫu nhiên `Z3-JAM` ở `6094.9 mm` (`-1` bộ; tổng mạng lưới vẫn `+4`) |
| `set_000600.json` | `30` | **`31`** | **`+1`** | `80.86% → 83.56%` | `7.29s → 29.17s` | `35.91s → 35.96s` | Sửa lỗi đóng băng `min_imprv > rem_gap` + `RAZOR-RALLY` (xóa 1L duy nhất!) |
| `set_000640.json` | `10` | **`11`** | **`+1`** | `77.97% → 85.77%` | `0.77s → 18.43s` | `44.32s → 24.23s` | Cavity-Guided 3-thread `Step90` + `Z1-FLAT` cắt `n=12` (nhanh gần `2×`!) |
| `set_000870.json` | `32` | **`33`** | **`+1`** | `81.88% → 84.43%` | `5.33s → 66.48s` | `27.42s → 75.21s` | Ultra-Razor `S2 BURST` + Stage 3 sub-mm finish (ăn thêm bộ mới `32→33`) |

## 3. Phân Bố Cắt Sớm `BAIL-TRAJ` V4.2 & 11 File Near-Miss Còn Lại (`best_w ≤ 6120 mm`)

- **Phân bố kích hoạt `BAIL` trên 100 file V4.2:** `Z3-JAM` = **36**, `Z2-FLAT` = **36**, `Z1-FLAT` = **9**, `Z0-HOPELESS` = **8**, `Z4-RAZOR` = **4**, `Z1-STALL` = **4**, `Z2-STALL` = **3**.
- **Cắt sớm không mất bộ:** **`53/100` file** (`Z2-FLAT=36`, `Z1-FLAT=9`, `Z0-HOPELESS=8`) cắt tức thì sau `2.4s–5.0s` khi mức `n+1` đứng phẳng; **`66/100` file** chạy nhanh hơn V3.0 (trên 94 file hòa điểm, V4.2 nhanh hơn `-17.6s` bất chấp 5 file mới được đẩy sâu để ăn thêm `+1` bộ!).

| # | File | `n → thử` (`UB`) | `WS-POOL` (`fam`) | `best_w` (mm) | Thiếu `Δw` (mm) | `BAIL` | `tot_t` |
|---:|---|---:|---|---:|---:|---|---:|
| 1 | `set_000110.json` | `17 → 18` (`21`) | `6073.7` (`MultilevelMelt`) | **`6007.1`** | **`+6.1`** | `Z4-RAZOR` | `97.3s` |
| 2 | `set_000660.json` | `12 → 13` (`15`) | `6170.4` (`MultilevelMelt`) | **`6032.8`** | **`+31.8`** | `Z4-RAZOR` | `29.9s` |
| 3 | `set_000310.json` | `7 → 8` (`9`) | `6162.6` (`MultilevelMelt`) | **`6045.2`** | **`+44.2`** | `Z4-RAZOR` | `101.6s` |
| 4 | `set_000880.json` | `26 → 27` (`31`) | `6129.4` (`MultilevelMelt`) | **`6047.3`** | **`+46.3`** | `Z4-RAZOR` | `60.2s` |
| 5 | `set_000130.json` | `37 → 38` (`41`) | `6077.5` (`MultilevelMelt`) | **`6053.2`** | **`+52.2`** | `Z3-JAM` | `36.4s` |
| 6 | `set_000630.json` | `16 → 17` (`19`) | `6087.4` (`MultilevelMelt`) | **`6063.1`** | **`+62.1`** | `Z3-JAM` | `28.4s` |
| 7 | `set_000380.json` | `11 → 12` (`14`) | `6130.0` (`MultilevelMelt`) | **`6094.9`** | **`+93.9`** | `Z3-JAM` | `81.0s` |
| 8 | `set_000400.json` | `31 → 32` (`36`) | `6095.2` (`Periodic`) | **`6095.2`** | **`+94.2`** | `Z3-JAM` | `21.7s` |
| 9 | `set_000970.json` | `19 → 20` (`22`) | `6134.9` (`MultilevelMelt`) | **`6103.2`** | **`+102.2`** | `Z3-JAM` | `64.7s` |
| 10 | `set_000530.json` | `26 → 27` (`30`) | `6103.3` (`MultilevelMelt`) | **`6103.3`** | **`+102.3`** | `Z3-JAM` | `22.1s` |
| 11 | `set_000590.json` | `14 → 15` (`17`) | `6137.9` (`MultilevelMelt`) | **`6106.5`** | **`+105.5`** | `Z3-JAM` | `38.9s` |

## 4. Top 12 File `stop_t` Lâu Nhất V4.2 (`max = 101.58s < 120s`)

| # | File | `tot_t` | `best_t` | `n / UB` (`pcs`) | `BAIL` | `elapsed / stall / lstall` | `best_w` cuối |
|---:|---|---:|---:|---:|---|---|---:|
| 1 | `set_000310.json` | **`101.58s`** | `0.29s` | `7/9` (`140`) | `Z4-RAZOR` | `99.4s / 15.9s / 9.0s` | `6045.2` |
| 2 | `set_000110.json` | **`97.30s`** | `6.75s` | `17/21` (`544`) | `Z4-RAZOR` | `90.0s / 56.6s / 18.0s` | `6007.1` |
| 3 | `set_000380.json` | **`81.02s`** | `0.39s` | `11/14` (`176`) | `Z3-JAM` | `77.8s / 12.0s / 8.8s` | `6094.9` |
| 4 | `set_000870.json` | **`75.21s`** | `66.48s` | `33/38` (`561`) | `Z2-FLAT` | `5.0s / 5.0s / 5.0s` | `6335.2` |
| 5 | `set_000970.json` | **`64.67s`** | `8.17s` | `19/22` (`361`) | `Z3-JAM` | `55.1s / 20.6s / 8.5s` | `6103.2` |
| 6 | `set_000000.json` | **`62.77s`** | `47.02s` | `32/35` (`384`) | `Z3-JAM` | `13.5s / 13.5s / 9.2s` | `6208.4` |
| 7 | `set_000880.json` | **`60.16s`** | `5.27s` | `26/31` (`364`) | `Z4-RAZOR` | `54.4s / 12.5s / 10.1s` | `6047.3` |
| 8 | `set_000520.json` | **`43.58s`** | `10.95s` | `28/33` (`532`) | `Z3-JAM` | `27.7s / 14.8s / 8.5s` | `6153.9` |
| 9 | `set_000590.json` | **`38.94s`** | `5.60s` | `14/17` (`392`) | `Z3-JAM` | `32.3s / 12.2s / 8.5s` | `6106.5` |
| 10 | `set_000670.json` | **`37.03s`** | `30.43s` | `13/14` (`468`) | `Z1-FLAT` | `3.4s / 3.4s / 3.4s` | `6489.9` |
| 11 | `set_000130.json` | **`36.35s`** | `7.57s` | `37/41` (`999`) | `Z3-JAM` | `26.9s / 24.8s / 8.5s` | `6053.2` |
| 12 | `set_000700.json` | **`36.10s`** | `18.05s` | `29/34` (`319`) | `Z3-JAM` | `16.9s / 16.9s / 6.5s` | `6181.1` |
