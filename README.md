# NestForge — 2D Irregular Nesting Solver (IT Hackathon 2026)

Bộ giải tối ưu sắp xếp 2D không đều (**2D Irregular Nesting — `Thoai V6.5`**) viết bằng Rust thuần trên Collision Detection Engine `jagua-rs = "=2.0.0"`, tối đa hóa số bộ hoàn chỉnh **`N`** rồi tối ưu tốc độ **`(N → Speed)`**, đảm bảo **`0 WA`** qua hậu kiểm `f64` độc lập (`CheckerF64`), **0% overfit tập train**, và đạt **kỷ lục toàn diện trên mọi bộ kiểm chứng** (`val_100 = 1,877`, `val_30 = 468`, `rand_50 = 969`, `real_exam_32` OOD `38/38` — **`218 / 218` `CheckerF64` PASS**, **`47 / 47` tests PASS**, binary `2.28 MB`).

---

## 1. Kiến trúc `NestForge-Thoai V6.5` (0% Overfit Đề Ẩn)

Mọi cơ chế trong `Thoai V6.5` đều thuần hình học, động học quỹ đạo & tối ưu vi kiến trúc CPU (tuyệt đối không phân nhánh theo hình dáng `train/*.json`), sẵn sàng cho mọi đề ẩn Qualifier & Finals (hình tròn `r = W/2`, đa giác `256` đỉnh, thanh chéo `> L`, tọa độ lệch `±80,000 mm`, khổ tấm bất kỳ `L × W`):

1. **Exact Bounds & OOD Competition Hardening (`preprocess.rs`, `geometry.rs`, `export.rs`, `constructive.rs`):**
   - Diện tích bù `+0.5 mm` chuẩn xác từ `shape_cd`, chặn trên định lý Groemer/Thue cho đề tròn đồng bán kính, và kiểm tra bất khả thi 720 góc (`< 5 ms`).
   - **`f64` Origin-Shift Centering:** Tự động trừ tâm bbox ở độ chính xác `f64` trước khi rút gọn đỉnh / chuyển `f32` cho mảnh có tọa độ thô `|x|, |y| > 1000 mm` (loại bỏ hoàn toàn sai số cắt cụt `f32` ở biên `±50k..80k mm`, giữ nguyên bit-for-bit trên dữ liệu chuẩn).
   - **Flat-Topped High-Res Circle Proxy (`r = W/2`):** Đa giác ngoại tiếp dịch pha `π/N` (`128` cạnh cho `r ≥ 200`), tạo cạnh phẳng chính xác tại `±r`, xử lý chuẩn xác hình tròn chạm kín khổ tấm `2r = W` trong khi bảo toàn `min_gap ≥ 1.005 mm`.
   - **Full `(W, L)` Orientation Cache & Diagonal Fallback:** Lọc góc theo cả `height ≤ w_jagua` lẫn `width ≤ l_target`, tự động quét góc chéo giải tích `±atan2(w_jagua, l_target)` + quét mịn `0.25°` (`720` bước) cho thanh dài chỉ đặt vừa theo đường chéo (`6080×35 mm`).
2. **4-Wide SIMD `PoleSoA` & Hybrid Dense/Sparse `GlsWeights` (`gls.rs`, `relax.rs`, `multilevel.rs`):**
   - Đệm mảng `PoleSoA` bội số `4` kết hợp **SIMD 4 làn tường minh (`aarch64` NEON + `x86_64` SSE2)** không rẽ nhánh cho `pair_overlap_penalty_bounded`, cân bằng đội uniform & Cavity-Guided `30×8`, CSR `TrackerSnapshot` không cấp phát lặp.
   - **Hybrid `GlsWeights` (`GLS_DENSE_LIMIT = 600`):** Giữ mảng phẳng siêu nhanh `Vec<f32>` cho `n ≤ 600` (0 ns phụ phí) và tự chuyển sang `FxHashMap<u64, f32>` cho `n > 600` — cắt **`4.3×` Peak RSS (`659.5 → 152.0 MB`)** và **`8.6×` Memory Footprint (`475.5 → 55.0 MB`)** ở quy mô `2,400` mảnh!
3. **Live In-SEP Loss Telemetry, Leader-Anchored `refined_seps` & Proportional `BAIL-TRAJ` (`gls.rs`):**
   - Cập nhật giảm tổn thất trực tiếp ngay trong vòng lặp `separate_gls_coop` kèm `loss_anchor_bits`, giới hạn `sep_cap_ms` theo số mảnh, và chốt cờ `refined_seps` neo theo đội dẫn đầu (`best_feas_w ≤ global_best + 3 mm`) để chặn hoàn toàn cắt sớm oan giữa `[SEP]` đầu tiên và trước `S2 BURST`.
   - Co giãn toàn bộ ngưỡng mm theo tỷ lệ `l_scale = (l_target / 6001.0).clamp(0.25, 4.0)` (bằng đúng `1.0` trên `6000×1500`, tự thích nghi trên tấm Finals `3000×3000` / `4000×1000` / `12000×1500`).
4. **Stage-3 `Continuous3D` Angle Unfreeze + Upgraded Seam-Band LNS (`gls.rs`, `constructive.rs`):**
   - Bảo vệ băng thông `Step90(t3)` ở `S2 BURST`, đồng thời mở khóa xoay liên tục `Continuous3D` + Adam torque cho đội thứ cấp & Stage 3 (`best_feas_w ≤ l_target + 48 mm`), điều quân `RAZOR-RALLY` rộng tới `+50 mm`, và kích hoạt `ruin_recreate_near_target` (`≤ 1.018 × l_target`, `210 ms` cap) kết hợp **Seam-Band Compaction** (khoét khe mật độ thấp, dịch cứng nửa phải, xếp lại bằng CDE BLF chặn trần) + **Tail/Cavity Pocket LNS**.
5. **Conditional Wave-2 Diversified Basin Restart (`mod.rs`, `multilevel.rs`):**
   - Chỉ kích hoạt khi Wave 1 dừng sớm trên vùng diện tích còn khả thi (`raw_util ≤ 85.5% && eff_util ≤ 88.0% && rem ≥ 35s`) — **`0.0s` phụ phí** trên các file đã bão hòa diện tích (`> 85.5%`).
   - Dựng bể khởi tạo mới khác biệt cấu trúc gồm các chế độ Cluster Defrag `6..=9` (neo trần, hoán đổi hướng `90°`, `HeterogeneousFirst`, xáo trộn khối), 6 chiến lược BLF đa dạng, và phép xoay cứng 180° **chống trôi f32 ULP (`rotate_solution_180`, 0% lật hình, 100% bảo toàn nghiệm tinh hoa Wave 1)** kèm `repack_tail_blf` tấn công đầu còn lại của tấm.

---

## 2. Kết quả Kiểm chứng Đa Bộ Đề (`--time 110 --threads 10 --jobs 1 --seed 42`)

Toàn bộ kết quả đều được chạy tuần tự độc lập (nhiệt độ Apple Silicon `< 65°C`) và hậu kiểm `100%` bằng `nestforge --verify` (`CheckerF64`, `0 WA`, `min_gap ≥ 1.0044 mm`):

| Bộ kiểm chứng | Phiên bản | **Tổng bộ `ΣN`** | **Δ `ΣN` vs V5.4** | **`W / T / L` (`N` vs V5.4)** | **Mean Util** | **`ΣWA` (mm²)** | **Sum `best_t`** | **Sum `stop_t` (Max)** | **`CheckerF64`** |
|---|---|---:|---:|---:|---:|---:|---:|---:|:---:|
| **`val_100`** (100 file khóa cứng) | **V6.5** | **`1,877`** | **`+1`** | `2W / 97T / 1L` | **`81.836%`** | `163,474,370` | **`769.76s`** (`-66.2s`) | `3,123.81s` (`97.12s`) | **100 / 100 PASS** |
| **`val_30`** (30 file khóa cứng) | **V6.4/V6.5*** | **`468`** | **`+2`** | **`2W / 28T / 0L`** | **`79.486%`** | `55,386,619` | `279.25s` | `870.92s` (`83.01s`) | **30 / 30 PASS** |
| **`rand_50`** (50 file blind test) | **V6.5** | **`969`** | **`+8`** | **`9W / 40T / 1L`** | **`82.088%`** | `80,604,210` | `553.98s` | `1,975.44s` (`108.58s`) | **50 / 50 PASS** |
| **Gộp `val_130`** (129 file unique) | **V6.5** | **`2,339`** | **`+3`** | — | **`81.315%`** | `216,929,909` | `1,046.98s` | `3,983.76s` (`97.12s`) | **129 / 129 PASS** |
| **Gộp `all_172`** (172 file unique) | **V6.5** | **`3,191`** | **`+11` ròng** | **`13W / 165T / 2L`** (180 lượt) | **`81.596%`** | `284,895,875` | `1,565.49s` | `5,593.18s` (`108.54s`) | **180 / 180 PASS** |
| **`real_exam_32` + OOD-6** (60s OOD) | **V6.5** | **`38 / 38`** | **`+3 N`** (`r=750`) | `4.3×` RSS / `8.6×` footprint | 8 hạng mục OOD | — | `7.4×` nhanh hơn (`6080×35`) | Max `< 60s` | **38 / 38 PASS** |

*\*Ghi chú: V6.5 đồng nhất bit-for-bit với V6.4 trên toàn bộ `val_30` (`6000×1500` đa giác, `max_abs ≤ 1000`). Tổng hợp toàn chiến dịch: **`218 / 218` hậu kiểm `CheckerF64` độc lập PASS (`0 WA`)** và **`47 / 47` unit + stress tests PASS (`0` cảnh báo biên dịch)**.*

### Đối chiếu chéo bất bại trên `N` với các nhánh & baseline khác

| Đối chiếu | Phạm vi giao | Baseline `ΣN` | **V6.5 `ΣN`** | **Δ `ΣN`** | **Tỉ số `N` (`W/T/L`)** | **1v1 `(N → Speed)`** |
|---|---|---:|---:|---:|---:|---:|
| vs `research/bench_val_100.csv` | `val_100` (100 file) | `1,787` | **`1,877`** | **`+90`** | **`70W / 30T / 0L`** | **`88W / 12L`** |
| vs `BENCHMARK-M5-110S-FULL100.csv` | 12 file giao | `189` | **`196`** | **`+7`** | **`7W / 5T / 0L`** | **`12W / 0L` (100%!)** |
| vs `NIGHT-FULL100-110S.csv` | 11 file giao | `202` | **`203`** | **`+1`** | **`1W / 10T / 0L`** | — |
| vs `development (249bcff)` | `val_30` (30 file) | `461` | **`468`** | **`+7`** | **`7W / 23T / 0L`** | **`18W / 12L`** (`-20.5s`) |
| vs `Thoai V3.0` | `val_100` (100 file) | `1,872` | **`1,877`** | **`+5`** | **`7W / 91T / 2L`** | `31W / 69L` |
| vs `Thoai V5.4` | `val_100` + `val_30` + `rand_50` | `3,303` | **`3,314`** | **`+11`** | **`13W / 165T / 2L`** | 5/5 kỷ lục `val_100` bảo toàn |

### Báo cáo chi tiết trong `reports/`
- **`val_100`:** [reports/val100_thoai_110s.csv](reports/val100_thoai_110s.csv) · [reports/val100_thoai_110s.md](reports/val100_thoai_110s.md) · [reports/val100_deep_analysis.md](reports/val100_deep_analysis.md) *(lưu trữ V5.4: [val100_thoai_v54_110s.csv](reports/val100_thoai_v54_110s.csv))*
- **`val_30`:** [reports/val30_thoai_110s.csv](reports/val30_thoai_110s.csv) · [reports/val30_thoai_110s.md](reports/val30_thoai_110s.md) · [reports/showdown_val30_110s.md](reports/showdown_val30_110s.md) *(lưu trữ V5.4: [val30_thoai_v54_110s.csv](reports/val30_thoai_v54_110s.csv))*
- **`rand_50` (Blind Test):** [reports/rand50_thoai_110s.csv](reports/rand50_thoai_110s.csv) · [reports/rand50_thoai_110s.md](reports/rand50_thoai_110s.md) *(lưu trữ V5.4: [rand50_thoai_v54_110s.csv](reports/rand50_thoai_v54_110s.csv))*
- **OOD Competition Stress (`real_exam_32`):** [reports/real_exam_32_ood_v65.md](reports/real_exam_32_ood_v65.md)

---

## 3. Cài đặt, Build & Test (Windows & MacBook / Linux)

Yêu cầu: [Rust toolchain](https://rustup.rs/) (`cargo` / `rustc`). Luôn bật `target-cpu=native` để tận dụng tối đa tập lệnh SIMD (NEON trên Apple Silicon, AVX2/FMA trên x86_64).

### Build Release & Chạy 47/47 Unit + Stress Tests
```bash
# MacBook (Apple Silicon M1–M5) / Linux
RUSTFLAGS="-C target-cpu=native" cargo build --release
RUSTFLAGS="-C target-cpu=native" cargo test --release
```
```powershell
# Windows (PowerShell)
$env:RUSTFLAGS="-C target-cpu=native"
cargo build --release
cargo test --release
```
File thực thi: `./target/release/nestforge` (hoặc `.\target\release\nestforge.exe` trên Windows).

---

## 4. Hướng dẫn Chạy (`solve`, `batch`, `--benchmark`, `verify`)

> **Tham số chuẩn thi đấu:**
> - `--time 110`: ngân sách thời gian mỗi file (`110s`, để dư an toàn dưới trần `120s`; test nhanh dùng `30`).
> - `--threads`: **MacBook M5 10-core** dùng `10`; **Windows 8C/16T** dùng `16` (chạy tuần tự `--jobs 1` giống môi trường chấm thi).

### 4.1. Giải 1 file → xuất JSON
```bash
# MacBook / Linux
./target/release/nestforge train/set_000294.json out/set_000294.json --time 110 --threads 10 --seed 42
```
```powershell
# Windows (PowerShell)
.\target\release\nestforge.exe train\set_000294.json out\set_000294.json --time 110 --threads 16 --seed 42
```

### 4.2. Giải hàng loạt cả thư mục (`batch`) → xuất cả JSON & `results.csv`
Lệnh `batch <IN_DIR> <OUT_DIR>` xuất đồng thời toàn bộ file nghiệm `.json` vào `<OUT_DIR>/` và bảng tổng hợp chuẩn 15 cột `<OUT_DIR>/results.csv` (có thể đổi bằng `--out-csv` và thêm `--out-md`):

```bash
# MacBook / Linux (tuần tự full 10 luồng chuẩn thi)
./target/release/nestforge batch in_dir out_dir --time 110 --threads 10 --jobs 1 --seed 42

# Hoặc chạy song song 2 file cùng lúc khi test nhanh
./target/release/nestforge batch in_dir out_dir --time 110 --threads 5 --jobs 2 --seed 42
```
```powershell
# Windows (PowerShell)
.\target\release\nestforge.exe batch in_dir out_dir --time 110 --threads 16 --jobs 1 --seed 42
```

### 4.3. Chạy Benchmark theo Manifest JSON (`--benchmark`)
```bash
./target/release/nestforge --benchmark manifest.json --dataset train \
  --out-csv results.csv --out-md results.md --time 110 --threads 10 --jobs 1 --seed 42
```

### 4.4. Hậu kiểm Độc lập `CheckerF64` (`verify` / `--verify`)
```bash
# Kiểm tra 1 file output bất kỳ (khớp đa giác/hình tròn, lọt khung, khoảng cách >= 1.000 mm, số bộ N)
./target/release/nestforge verify train/set_000294.json out/set_000294.json
```

### 4.5. Bốc ngẫu nhiên `<K>` file từ `train/` để thử nghiệm nhanh
```bash
# MacBook / Linux (seed cố định 42)
mkdir -p in_rand out_rand
python3 -c "import glob, random, shutil; random.seed(42); [shutil.copy(f, 'in_rand/') for f in random.sample(sorted(glob.glob('train/*.json')), 30)]"
```
```powershell
# Windows (PowerShell)
New-Item -ItemType Directory -Force -Path in_rand, out_rand | Out-Null
Get-ChildItem train\*.json | Get-Random -SetSeed 42 -Count 30 | Copy-Item -Destination in_rand\
```
