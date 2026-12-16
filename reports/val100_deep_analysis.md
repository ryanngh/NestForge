# Phân Tích Chuyên Sâu 100 File `val_100` (110s, 10 Luồng) — NestForge-Thoai V3.0

- **Phiên bản:** `NestForge-Thoai` V3.0 (`02e034d`, biên dịch `RUSTFLAGS="-C target-cpu=native"`)
- **Cấu hình chuẩn thi:** `--time 110 --threads 10 --jobs 1 --seed 42` trên 100 file khóa cứng `val_100` (`set_000000.json`..`set_000990.json`)
- **Hậu kiểm độc lập `CheckerF64`:** **`100 / 100 PASS`** (`AUDIT_FAILURES = 0`, `min_gap = 1.004283 mm ≥ 1.000 mm`, `max_fit_err ≤ 8.8e-10`)

## 1. Tổng Quan Kết Quả `val_100` & Tổ Hợp `val_130`

| Chỉ số | `Thoai` V3.0 (`val_100` 110s) | Baseline cũ `bench_val_100` | Chênh lệch (`Δ`) |
|---|---:|---:|---:|
| **Tổng số bộ `Σn`** | **`1872`** (`n_UB_eff = 2185`) | `1787` | **`+85` bộ (`69W / 30T / 1L`)** |
| **Đường cong Anytime (`LBF → 20s → 60s → 110s`)** | **`1712 → 1867 → 1871 → 1872`** | `1712 → 1783 → 1787 → 1787` | **`99.73%` tổng điểm đạt trong `≤ 20s`** |
| **Hiệu suất TB (`Mean Util`)** | **`81.642%`** | `78.044%` | **`+3.598 pp`** |
| **Tổng Waste Area `ΣWA`** | **`165,223,342.44 mm²`** | `197,604,179.32 mm²` | **`-32,380,836.88 mm²`** |
| **Tổng / TB `best_t`** | **`768.9s` (`7.69s/file`)** | `618.6s` (`6.19s`) | Đạt `+85` bộ nhiều hơn hẳn |
| **Tổng / TB / Max `stop_t`** | **`2191.1s` (`21.91s/file`, max `86.45s`)** | `2,925.6s` (`29.26s`, `@30s`) | **`-734.5s` (`-25.1%`)** dù trần `110s` |

### Đối chiếu chéo các tập giao nhau & Tổng hợp `val_130` (`129` file khóa cứng)
- **Giao với `NIGHT-FULL100-110S.csv` (`dev d5813bc` 110s, `11` file chung):** `Thoai = 204` vs `dev = 202` (**`+2` bộ, `2W / 9T / 0L`** — ăn thêm `set_000200` `20 vs 19` và `set_000980` `24 vs 23`).
- **Giao với `BENCHMARK-M5-110S-FULL100.csv` (`12` file chung):** `Thoai = 193` vs `M5-110s = 189` (**`+4` bộ, `4W / 8T / 0L`**).
- **Giao với `val30_dev_110s.csv` (`dev 249bcff`, `1` file chung):** `Thoai = 6` vs `dev = 6` (`set_000230.json` hòa `6=6`).
- **Tổng hợp `val_130` (`129` file test khóa cứng = `val_100 ∪ val_30`):** **`Σn = 2332` bộ**, **`Mean Util = 81.081%`**, `ΣWA = 219,649,037 mm²`, `sum_best_t = 917.31s` (`7.11s/file`), `sum_total_t = 2714.68s` (`21.04s/file`), **`129/129 PASS`**.

## 2. Nhóm A — Mỏ Vàng Near-Miss `+1 N` (18 File Sát Đích `best_w ≤ 6120 mm` Ở Mức `n+1`)

Đây là **18 file có khả năng bật thêm `+1` bộ cao nhất** (`6` file vào vùng dao cạo `Z4-RAZOR` chỉ còn thiếu **`1.9 – 21.6 mm`** trên tổng khổ `6001 mm`!). Đặc biệt `set_000600.json` là **file duy nhất (`1L/100`) thua `bench_val_100` (`30 vs 31`)**, dừng ở **`6002.9 mm` — thiếu đúng `1.9 mm`**.

| # | File | `n → thử` (`UB`) | `WS-POOL` (`fam`) | `best_w` (mm) | Thiếu `Δw` (mm) | `min_l` sát đích | `BAIL` | `tot_t` | `it/s` |
|---:|---|---:|---|---:|---:|---:|---|---:|---:|
| 1 | `set_000600.json` | `30 → 31` (`36`) | `6034.9` (`Periodic`) | **`6002.9`** | **`+1.9`** | `1850@6001.0` | `Z4-RAZOR` | `35.9s` | `237` |
| 2 | `set_000640.json` | `10 → 11` (`12`) | `6027.8` (`MultilevelMelt`) | **`6007.0`** | **`+6.0`** | `364@6001.0` | `Z4-RAZOR` | `44.3s` | `208` |
| 3 | `set_000110.json` | `17 → 18` (`21`) | `6073.7` (`MultilevelMelt`) | **`6016.8`** | **`+15.8`** | `874@6001.7` | `Z4-RAZOR` | `40.5s` | `150` |
| 4 | `set_000000.json` | `31 → 32` (`35`) | `6026.0` (`MultilevelMelt`) | **`6017.7`** | **`+16.7`** | `1411@6002.6` | `Z4-RAZOR` | `30.1s` | `364` |
| 5 | `set_000050.json` | `19 → 20` (`23`) | `6029.5` (`MultilevelMelt`) | **`6020.0`** | **`+19.0`** | `906@6005.0` | `Z4-RAZOR` | `32.4s` | `157` |
| 6 | `set_000880.json` | `26 → 27` (`31`) | `6129.4` (`MultilevelMelt`) | **`6022.6`** | **`+21.6`** | `1153@6007.6` | `Z4-RAZOR` | `39.7s` | `316` |
| 7 | `set_000130.json` | `37 → 38` (`41`) | `6077.5` (`MultilevelMelt`) | **`6053.2`** | **`+52.2`** | `577@6038.0` | `Z3-JAM` | `26.7s` | `66` |
| 8 | `set_000400.json` | `31 → 32` (`36`) | `6095.2` (`Periodic`) | **`6066.6`** | **`+65.6`** | `1422@6042.3` | `Z3-JAM` | `50.4s` | `134` |
| 9 | `set_000310.json` | `7 → 8` (`9`) | `6162.6` (`MultilevelMelt`) | **`6068.1`** | **`+67.1`** | `2088@6043.9` | `Z3-JAM` | `40.1s` | `465` |
| 10 | `set_000660.json` | `12 → 13` (`15`) | `6170.4` (`MultilevelMelt`) | **`6076.0`** | **`+75.0`** | `2182@6051.7` | `Z3-JAM` | `37.4s` | `184` |
| 11 | `set_000630.json` | `16 → 17` (`19`) | `6087.4` (`MultilevelMelt`) | **`6087.4`** | **`+86.4`** | `988@6063.1` | `Z3-JAM` | `24.5s` | `90` |
| 12 | `set_000590.json` | `14 → 15` (`17`) | `6137.9` (`MultilevelMelt`) | **`6088.9`** | **`+87.9`** | `1969@6064.6` | `Z3-JAM` | `45.2s` | `203` |
| 13 | `set_000430.json` | `15 → 16` (`18`) | `6201.4` (`Periodic`) | **`6093.6`** | **`+92.6`** | `2210@6069.3` | `Z3-JAM` | `29.9s` | `330` |
| 14 | `set_000530.json` | `26 → 27` (`30`) | `6103.3` (`MultilevelMelt`) | **`6103.3`** | **`+102.3`** | `1926@6078.8` | `Z3-JAM` | `20.5s` | `84` |
| 15 | `set_000870.json` | `32 → 33` (`38`) | `6217.0` (`MultilevelMelt`) | **`6105.9`** | **`+104.9`** | `2637@6081.5` | `Z3-JAM` | `27.4s` | `210` |
| 16 | `set_000970.json` | `19 → 20` (`22`) | `6134.9` (`MultilevelMelt`) | **`6109.6`** | **`+108.6`** | `3302@6085.1` | `Z3-JAM` | `48.4s` | `200` |
| 17 | `set_000930.json` | `27 → 28` (`32`) | `6299.7` (`MultilevelMelt`) | **`6112.2`** | **`+111.2`** | `1016@6087.7` | `Z3-JAM` | `24.4s` | `255` |
| 18 | `set_000740.json` | `27 → 28` (`31`) | `6117.9` (`MultilevelMelt`) | **`6117.9`** | **`+116.9`** | `3525@6093.4` | `Z3-JAM` | `23.1s` | `123` |

### 3 Lỗi Gốc Trong V3.0 Khiến Mất Các Bộ Near-Miss Này (Chứng Minh Từ Trace)
1. **Lỗi `min_imprv = 2.10 mm > rem_gap` (`src/solver/gls.rs:151`) làm cắt sớm oan `set_000600.json`:** Khi `best_w` giảm từ `6004.7 → 6002.9 mm` (`-1.8 mm`), khoảng cách còn lại chỉ còn **`1.9 mm`**, nhỏ hơn ngưỡng `min_imprv = max(2.0, 0.00035 * 6001) = 2.10 mm`! Vì vậy `imprv_anchor_w` bị **đóng băng ở `6004.7`**, làm `stall` bị đếm giả thành `18.6s` và kích `BAIL-Z4-RAZOR` ở `27.7s` khi còn tới `82s` ngân sách.
2. **Lỗi cờ `!had_step2_cluster_ws` (`src/solver/mod.rs:1033`) + lãng phí 30–70% CPU vào nhánh kém:** Trên `set_000000.json` (`n=32`), 96 cụm trong `mode=5` chỉ chiếm **`5507.0 mm`** (dư gần `500 mm`!), phần mảnh lẻ đuôi đẩy lên `6026.0 mm`, nhưng `repack_tail_blf` bị **bỏ qua hoàn toàn** chỉ vì `level_cluster_ws` (`mode=1`, `6138.9 mm`) khác `None`! Đồng thời `teams[0]` (`3/10` core) lại khởi tạo từ `Periodic = 6302.2 mm` (`+276 mm` xấu hơn `star_w`) và ở `set_000600` có tới **7/10 thread** kẹt ở `6130–6501 mm` thay vì gom lực ép vùng `6002.9 mm`.
3. **Lấy mẫu mù 50 điểm uniform (`gls.rs:1333`) & cắt ngẫu nhiên Stage 3 (`gls.rs:2437`):** Ở mật độ `82–89%`, >95% mẫu uniform rơi vào vùng kín đặc thay vì nhảy vào các hốc trống (cavities), và Stage 3 vẫn cắt `sp = rng.range_f32(0.0, best_feas_w)` xé ngang các cụm ghép khóa `91%`-fill.

## 3. Nhóm B — 15 File Utilization Thấp Nhất (`73.88% – 78.07%`) & Nguyên Nhân Hình Học

| # | File | `n / UB` (`LBF`) | `Util` | Nếu `+1` bộ | `WA (mm²)` | `types/pcs` | `solidity` | `max_box (mm)` | `WS n+1` (`fam`) | `tot_t` |
|---:|---|---:|---:|---:|---:|---:|---:|---|---|---:|
| 1 | `set_000470.json` | `8/10` (`8`) | `73.88%` | `83.11%` | `2,350,917` | `14/30` | `0.832` | `229×541` | `6301 (MultilevelMelt)` | `12.1s` |
| 2 | `set_000310.json` | `7/9` (`7`) | `73.97%` | `84.54%` | `2,342,501` | `8/20` | `0.899` | `237×508` | `6163 (MultilevelMelt)` | `40.1s` |
| 3 | `set_000570.json` | `8/10` (`8`) | `74.17%` | `83.44%` | `2,324,509` | `15/33` | `0.886` | `203×474` | `6250 (MultilevelMelt)` | `12.1s` |
| 4 | `set_000350.json` | `9/11` (`9`) | `74.59%` | `82.88%` | `2,286,809` | `15/33` | `0.844` | `203×445` | `6230 (MultilevelMelt)` | `14.8s` |
| 5 | `set_000420.json` | `10/13` (`10`) | `74.91%` | `82.41%` | `2,257,668` | `14/32` | `0.873` | `176×366` | `6449 (Periodic)` | `12.2s` |
| 6 | `set_000030.json` | `11/14` (`11`) | `75.94%` | `82.84%` | `2,165,323` | `10/17` | `0.884` | `229×488` | `6211 (MultilevelMelt)` | `16.7s` |
| 7 | `set_000040.json` | `7/9` (`7`) | `76.41%` | `87.32%` | `2,123,468` | `13/28` | `0.885` | `211×496` | `6536 (MultilevelMelt)` | `8.0s` |
| 8 | `set_000720.json` | `9/11` (`8`) | `76.52%` | `85.02%` | `2,113,087` | `14/31` | `0.896` | `203×406` | `6470 (MultilevelMelt)` | `12.1s` |
| 9 | `set_000580.json` | `10/12` (`10`) | `76.83%` | `84.51%` | `2,085,682` | `15/31` | `0.823` | `216×497` | `6295 (MultilevelMelt)` | `13.0s` |
| 10 | `set_000480.json` | `8/10` (`7`) | `77.13%` | `86.78%` | `2,057,989` | `16/32` | `0.868` | `213×511` | `6575 (MultilevelMelt)` | `9.2s` |
| 11 | `set_000110.json` | `17/21` (`16`) | `77.34%` | `81.89%` | `2,039,683` | `13/32` | `0.864` | `169×371` | `6074 (MultilevelMelt)` | `40.5s` |
| 12 | `set_000660.json` | `12/15` (`11`) | `77.38%` | `83.83%` | `2,036,051` | `14/32` | `0.857` | `185×483` | `6170 (MultilevelMelt)` | `37.4s` |
| 13 | `set_000500.json` | `10/12` (`9`) | `77.77%` | `85.55%` | `2,000,529` | `12/28` | `0.883` | `215×540` | `6487 (MultilevelMelt)` | `9.0s` |
| 14 | `set_000640.json` | `10/12` (`10`) | `77.97%` | `85.77%` | `1,982,839` | `16/40` | `0.906` | `217×468` | `6028 (MultilevelMelt)` | `44.3s` |
| 15 | `set_000990.json` | `15/18` (`14`) | `78.07%` | `83.28%` | `1,973,392` | `16/34` | `0.841` | `166×382` | `6219 (MultilevelMelt)` | `16.6s` |

**Chẩn đoán hình học nhóm Utilization thấp:**
- **Hiệu ứng lượng tử `N` nhỏ (`n = 7..11`):** Mỗi bước nhảy `+1` bộ tăng tới **`+8.0%..+10.9%` utilization** (`set_000040`: `76.41% → 87.32%`, `set_000480`: `77.13% → 86.78%`, `set_000470`: `73.88% → 83.11%`). Trong đó 2 file cực tiềm năng là **`set_000310.json`** (`7 → 8`, đã ép xuống `6068.1 mm` chỉ còn `+67.1 mm`!) và **`set_000660.json`** (`12 → 13`, `+75.0 mm`), cùng **`set_000640.json`** (`10 → 11`, chỉ còn **`+6.0 mm`**!).
- **Hiệu ứng lệch bội số khổ dọc `W = 1500 mm`:** Hầu hết top 10 file thấp nhất đều chứa mảnh lớn cạnh dài **`474 – 541 mm`** (`set_000470`: `541 mm`, `set_000310`: `508 mm`, `set_000480`: `511 mm`, `set_000580`: `497 mm`, `set_000040`: `496 mm`, `set_000030`: `488 mm`). Khi xếp đứng 2 mảnh chỉ hết `~1000 mm` (dư dải chết `~500 mm` dọc biên trên), nhưng xếp 3 mảnh (`3 × 508 = 1524 mm > 1500 mm`) bị tràn khổ! Trên `set_000420.json`, Cluster BLF (`6888 mm`) còn thua cả Periodic (`6449 mm`) `+439 mm` vì cụm cặp đồng nhất không tối ưu tổng chiều cao cột sát `1500 mm`. Giải pháp V4.0: **tổng hợp cột ghép 2–3 mảnh bù chiều rộng `W = 1500 mm` (`height ∈ [1360, 1499] mm`)**.

## 4. Nhóm C — 15 File `stop_t` Lâu Nhất & Kiểm Toán Cắt Sớm (`BAIL-TRAJ`)

| # | File | `tot_t` | `best_t` | Đuôi chờ (`tail`) | `n / UB` (`pcs`) | `BAIL` | `elapsed / stall / lstall` | `best_w` cuối | Nhận định |
|---:|---|---:|---:|---:|---:|---|---|---:|---|
| 1 | `set_000380.json` | **`86.45s`** | `80.50s` | `5.96s` | `12/14` (`192`) | `Z1-STALL` | `5.5s / 5.5s / 5.5s` | `6654.4` | **Ăn bộ muộn thật** |
| 2 | `set_000980.json` | **`56.87s`** | `47.39s` | `9.48s` | `24/28` (`576`) | `Z2-STALL` | `8.5s / 8.5s / 8.5s` | `6445.4` | **Ăn bộ muộn thật** |
| 3 | `set_000610.json` | **`52.28s`** | `39.89s` | `12.39s` | `25/28` (`550`) | `Z2-STALL` | `8.5s / 8.5s / 8.5s` | `6262.6` | **Ăn bộ muộn thật** |
| 4 | `set_000400.json` | **`50.45s`** | `6.16s` | `44.29s` | `31/36` (`558`) | `Z3-JAM` | `42.7s / 8.8s / 8.1s` | `6066.6` | **Đuôi chờ vô ích (cắt được)** |
| 5 | `set_000970.json` | **`48.42s`** | `7.59s` | `40.84s` | `19/22` (`361`) | `Z3-JAM` | `39.6s / 8.8s / 8.1s` | `6109.6` | **Đuôi chờ vô ích (cắt được)** |
| 6 | `set_000590.json` | **`45.19s`** | `5.55s` | `39.64s` | `14/17` (`392`) | `Z3-JAM` | `38.9s / 8.8s / 8.8s` | `6088.9` | **Đuôi chờ vô ích (cắt được)** |
| 7 | `set_000640.json` | **`44.32s`** | `0.77s` | `43.55s` | `10/12` (`400`) | `Z4-RAZOR` | `39.1s / 20.4s / 9.0s` | `6007.0` | Near-Miss `Z4` sát đích |
| 8 | `set_000110.json` | **`40.46s`** | `6.75s` | `33.71s` | `17/21` (`544`) | `Z4-RAZOR` | `33.2s / 12.5s / 9.1s` | `6016.8` | Near-Miss `Z4` sát đích |
| 9 | `set_000310.json` | **`40.06s`** | `0.24s` | `39.82s` | `7/9` (`140`) | `Z3-JAM` | `37.9s / 11.0s / 6.5s` | `6068.1` | **Đuôi chờ vô ích (cắt được)** |
| 10 | `set_000880.json` | **`39.66s`** | `5.39s` | `34.26s` | `26/31` (`364`) | `Z4-RAZOR` | `33.8s / 12.5s / 12.5s` | `6022.6` | Near-Miss `Z4` sát đích |
| 11 | `set_000670.json` | **`38.71s`** | `30.83s` | `7.88s` | `13/14` (`468`) | `Z1-STALL` | `5.5s / 5.5s / 5.5s` | `6489.9` | **Ăn bộ muộn thật** |
| 12 | `set_000660.json` | **`37.38s`** | `6.44s` | `30.94s` | `12/15` (`384`) | `Z3-JAM` | `29.7s / 14.5s / 6.5s` | `6076.0` | **Đuôi chờ vô ích (cắt được)** |
| 13 | `set_000600.json` | **`35.91s`** | `7.29s` | `28.62s` | `30/36` (`660`) | `Z4-RAZOR` | `27.7s / 18.6s / 9.0s` | `6002.9` | Near-Miss `Z4` sát đích |
| 14 | `set_000050.json` | **`32.40s`** | `5.72s` | `26.67s` | `19/23` (`418`) | `Z4-RAZOR` | `25.8s / 12.5s / 12.1s` | `6020.0` | Near-Miss `Z4` sát đích |
| 15 | `set_000020.json` | **`30.79s`** | `21.08s` | `9.72s` | `35/41` (`770`) | `Z2-STALL` | `8.5s / 8.5s / 8.5s` | `6233.5` | **Ăn bộ muộn thật** |

### Thống kê phân bố `BAIL-TRAJ` & Giới hạn cắt sớm an toàn (`0` mất bộ)
- **Phân bố kích hoạt `BAIL` trên 100 file:** `Z2-STALL` = **41**, `Z3-JAM` = **32**, `Z1-STALL` = **19**, `Z4-RAZOR` = **6**, `Z2-VEL` = **2**.
- **Tổng thời gian đuôi (`Σ(tot_t - best_t)`):** **`1422.2s / 2191.1s` (`64.9%`)**!
- **Mức thất bại `n+1` đứng yên 0 tiến triển ngay từ `t = 0.0s` (`elapsed ≈ stall`):** **`72 / 100` file** (`41` file `Z2-STALL` chờ đủ `8.5s` + `19` file `Z1-STALL` chờ đủ `5.5s` mà không cải thiện nổi `2 mm`!).
- **Biên an toàn thực nghiệm trên toàn bộ `33` mức mà GLS giải thành công trong 100 file:**
  - Rộng nhất từng giải được: `set_000280.json` (`n=12`, `star=6208.8`, `ratio=1.0346`, `best_t=5.7s`), `set_000760.json` (`n=26`, `star=6141.6`, `ratio=1.0234`, `best_t=11.8s`), `set_000220.json` (`n=10`, `star=6139.8`, `ratio=1.0231`, `best_t=6.0s`), `set_000380.json` (`n=12`, `star=6130.0`, `ratio=1.0215`, `best_t=80.5s`), `set_000450.json` (`n=30`, `star=6103.7`, `ratio=1.0171`, `best_t=8.8s`).
  - **0 / 100 file** giải thành công khi `init star_w > 6208.8 mm` (`ratio > 1.0346`)!
- **Các file thắng muộn thật sự (`best_t > 12s`) cần bảo vệ tuyệt đối:** `set_000380.json` (`n=12`, `best_t=80.5s`), `set_000980.json` (`n=24`, `best_t=47.4s`), `set_000610.json` (`n=25`, `best_t=39.9s`), `set_000670.json` (`n=13`, `best_t=30.8s`), `set_000020.json` (`n=35`, `best_t=21.1s`), `set_000700.json` (`n=29`, `best_t=14.1s`). Cả 5 file `best_t > 20s` đều xuất phát với `star_w ≤ 6130 mm` (`ratio ≤ 1.0215`) và liên tục nén sớm ngay trong 6s đầu.
- **Kết luận cắt sớm:** Hoàn toàn cắt thêm được **`~700–900s` trên 100 file** (kéo `stop_t` TB từ **`21.91s` → `~13.0–14.5s/file`**) với **0 mất bộ** nhờ 4 cơ chế hoàn toàn không overfit: `Z0-HOPELESS` (`ratio > 1.095` phẳng `1.8s`), `Z1/Z2-FLAT-ZERO` (`last_imprv_ms == 0` sau `3.2s / 4.8s`), `Z3-WINDOW-ETA` (chặn các file `set_000400/970/590/310` nhích `2mm/7s` suốt `38–43s` mà ETA `> 65s`), và hủy luồng dư ở Step 2 / `WS-POOL`.

## 5. Nhóm D — Nút Thắt Tốc Độ Quét (`it/s` Thấp Nhất Trên Các Bài Đông Mảnh)

| # | File | Tổng mảnh `n×pcs` | Số đỉnh/bộ | Tốc độ TB `it/s` | `gap` mức `n+1` | Ghi chú |
|---:|---|---:|---:|---:|---:|---|
| 1 | `set_000210.json` | `840` (`35×24`) | `312` | **`35.5 it/s`** | `+200.2 mm` | `eval_candidate` transform đỉnh sớm |
| 2 | `set_000070.json` | `900` (`36×25`) | `430` | **`40.9 it/s`** | `+209.0 mm` | `eval_candidate` transform đỉnh sớm |
| 3 | `set_000240.json` | `828` (`36×23`) | `455` | **`53.5 it/s`** | `+184.6 mm` | `eval_candidate` transform đỉnh sớm |
| 4 | `set_000790.json` | `390` (`15×26`) | `441` | **`53.5 it/s`** | `+288.9 mm` | `eval_candidate` transform đỉnh sớm |
| 5 | `set_000820.json` | `736` (`23×32`) | `502` | **`62.0 it/s`** | `+154.3 mm` | `eval_candidate` transform đỉnh sớm |
| 6 | `set_000130.json` | `999` (`37×27`) | `393` | **`66.4 it/s`** | `+52.2 mm` | `eval_candidate` transform đỉnh sớm |
| 7 | `set_000670.json` | `468` (`13×36`) | `406` | **`66.6 it/s`** | `+488.9 mm` | `eval_candidate` transform đỉnh sớm |
| 8 | `set_000490.json` | `744` (`31×24`) | `348` | **`67.0 it/s`** | `+174.4 mm` | `eval_candidate` transform đỉnh sớm |
| 9 | `set_000250.json` | `945` (`35×27`) | `462` | **`70.8 it/s`** | `+215.8 mm` | `eval_candidate` transform đỉnh sớm |
| 10 | `set_000510.json` | `782` (`34×23`) | `319` | **`72.5 it/s`** | `+162.7 mm` | `eval_candidate` transform đỉnh sớm |
| 11 | `set_000980.json` | `576` (`24×24`) | `602` | **`74.4 it/s`** | `+444.4 mm` | `eval_candidate` transform đỉnh sớm |
| 12 | `set_000330.json` | `775` (`31×25`) | `516` | **`80.5 it/s`** | `+144.0 mm` | `eval_candidate` transform đỉnh sớm |

**Gốc rễ tốc độ (`src/solver/gls.rs:900` & `591-780`):**
1. Trong `CollisionTracker::eval_candidate` (`gls.rs:900`) — vòng lặp nóng nhất toàn solver — mã hiện tại gọi `scratch.transform_from(base_shape.as_ref(), &transf)` (xoay tịnh tiến toàn bộ đỉnh đa giác) **trước** khi kiểm tra va chạm surrogate pole (`collect_surrogate_collisions_until`), dù **`>85%` ứng viên bị loại ngay ở bước surrogate**! Chuyển sang xoay trực tiếp 8–16 pole (`PoleSoA`) bằng `(sin, cos)` và chỉ `transform_from` toàn bộ đỉnh khi vượt qua surrogate dự kiến tăng tốc `it/s` lên **`2.0× – 2.8×`** — trực tiếp cứu các bài nặng `62–90 it/s` như `set_000130` (`+52.2 mm`), `set_000630` (`+86.4 mm`), `set_000530` (`+102.3 mm`), `set_000160` (`+133.1 mm`).
2. `TrackerSnapshot` (`gls.rs:591`) đang cấp phát lại `N` vector `Vec<Vec<(usize, f32)>>` trên heap ở mỗi vòng cải thiện & đồng bộ coop worker; tái sử dụng bộ đệm phẳng (`save_into` / `restore_from`) triệt tiêu toàn bộ chi phí allocator.
