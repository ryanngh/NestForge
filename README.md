# NestForge — 2D Irregular Nesting Solver (IT Hackathon 2026)

Bộ giải tối ưu sắp xếp 2D không đều (**2D Irregular Nesting**) viết bằng Rust trên Collision Detection Engine `jagua-rs = "=2.0.0"` (`0 WA` qua hậu kiểm `CheckerF64`).

---

## 1. Build Rust (Windows & MacBook)

Yêu cầu: đã cài [Rust](https://rustup.rs/) (`cargo` / `rustc`).

### Windows (PowerShell)
```powershell
$env:RUSTFLAGS="-C target-cpu=native"
cargo build --release
```
File chạy: `.\target\release\nestforge.exe` *(khuyến nghị bật `target-cpu=native` để tận dụng AVX2/FMA)*

### MacBook (Apple Silicon M1–M5) / Linux
```bash
RUSTFLAGS="-C target-cpu=native" cargo build --release
```
File chạy: `./target/release/nestforge`

---

## 2. Bốc Random `<K>` File Từ `train/`

Thay `<K>` bằng số file muốn test (ví dụ `30` hoặc `100`):

### Windows (PowerShell)
```powershell
New-Item -ItemType Directory -Force -Path in_rand, out_rand | Out-Null
Get-ChildItem train\*.json | Get-Random -Count <K> | Copy-Item -Destination in_rand\
```
*(Muốn cố định bộ random để đối chiếu giữa 2 máy: thêm `-SetSeed 42` sau `Get-Random -Count <K>`.)*

### MacBook / Linux
```bash
mkdir -p in_rand out_rand
python3 -c "import glob, random, shutil; random.seed(42); [shutil.copy(f, 'in_rand/') for f in random.sample(sorted(glob.glob('train/*.json')), <K>)]"
```

---

## 3. Hướng dẫn Chạy (Set `--time`, `--threads`, Xuất cả JSON & CSV)

> **Gợi ý chọn tham số:**
> - `--time`: thời gian tối đa mỗi file (thi thật: `110`, test nhanh: `30`).
> - `--threads`: **Windows 8C/16T** dùng `16`; **MacBook M5 10-core** dùng `10` (đúng số nhân vật lý).

### 3.1. Chạy 1 file → xuất JSON vào folder
```powershell
# Windows
.\target\release\nestforge.exe train\set_000294.json out_rand\set_000294.json --time 110 --threads 16
```
```bash
# MacBook
./target/release/nestforge train/set_000294.json out_rand/set_000294.json --time 110 --threads 10
```

### 3.2. Chạy cả folder → tự động xuất cả JSON lẫn `results.csv` vào trong `out_rand/`
Chạy `batch <IN_DIR> <OUT_DIR>` sẽ tự động xuất **cùng lúc**:
1. Toàn bộ file nghiệm **`.json`** vào thư mục `<OUT_DIR>/`
2. File **`<OUT_DIR>/results.csv`** (ví dụ `out_rand/results.csv`, có thể đổi bằng `--out-csv <đường_dẫn.csv>`) chuẩn 15 cột (3 cột mốc thời gian tự đổi theo `--time`, mặc định với `--time 110` là `n_20s, n_60s, n_110s`; với `--time 30` là `n_6s, n_18s, n_30s`): `file, n_types, pieces_per_set, n_ub, n_ub_eff, n_lbf, n_<20%T>s, n_<60%T>s, n_<T>s, best_time_s, total_time_s, wa_mm2, util_pct, min_gap_mm, checker_ok`

#### Windows (PowerShell)
```powershell
# Chạy tuần tự từng file (mỗi file ăn full 16 luồng — giống thi thật)
.\target\release\nestforge.exe batch in_rand out_rand --time 110 --threads 16

# Hoặc chạy song song 4 file cùng lúc cho nhanh
.\target\release\nestforge.exe batch in_rand out_rand --time 110 --threads 4 --jobs 4
```

#### MacBook (M5 10-core) / Linux
```bash
# Chạy tuần tự từng file (full 10 nhân — giống thi thật)
./target/release/nestforge batch in_rand out_rand --time 110 --threads 10

# Hoặc chạy song song 2 file cùng lúc cho nhanh
./target/release/nestforge batch in_rand out_rand --time 110 --threads 5 --jobs 2
```
*(Có thể thêm `--out-csv <tên.csv>` để đổi tên file CSV, hoặc `--out-md <tên.md>` nếu muốn xuất thêm bảng Markdown.)*

---

## 4. Hậu kiểm Output JSON (`verify`)
```powershell
# Kiểm tra 1 file
.\target\release\nestforge.exe verify in_rand\set_000294.json out_rand\set_000294.json
```

---

## 5. Kiến trúc `Thoai V5.4` & Kết quả Benchmark `val_30` / `val_100` (0% Overfit Đề Ẩn)

Nhánh **`Thoai`** xây dựng độc lập từ nền sạch `d5813bc` theo hướng tối ưu hình học, động học quỹ đạo & vi kiến trúc CPU thuần túy (**0 đặc trưng hình dáng tập train**, an toàn tuyệt đối trên đa giác 256 đỉnh, hình tròn và thanh nghiêng đề ẩn, **`39/39` unit + stress tests PASS**, binary strip chỉ **`2.2 MB`**):

- **Exact Bounds & Fast Feasibility:** Diện tích bù `+0.5 mm` chuẩn xác từ `shape_cd`, chặn trên định lý Groemer/Thue cho đề tròn đồng bán kính, và kiểm tra bất khả thi 720 góc (`< 5 ms`).
- **Interlocking Cluster, Ribbon-Complement & Persistent-Pool Warm-Start:** Ghép cặp chéo trái–phải `(A, B)`, chồng mảnh cong `0°` (`((((`), tổ hợp cột bù khổ dọc `W = 1500 mm` cho bài mảnh lớn (`n_ub_eff ≤ 16`), chạy song song 6 chế độ Cluster BLF + `repack_tail_blf` trên **1 `rayon::ThreadPool` tái sử dụng xuyên suốt phiên giải** (tối ưu kiểu Zig, không lặp tạo/hủy luồng OS), hủy sớm nhánh Step 2 khi đã chạm `n_ub_eff`, và 3-Tier Team Scaling.
- **4-Wide Hardware SIMD `PoleSoA`, Cavity-Guided GLS & Persistent Stage-3 Razor Rally:** Đệm mảng `PoleSoA` bội số `4` kết hợp **SIMD 4 làn tường minh (`aarch64` NEON + `x86_64` SSE2)** không rẽ nhánh cho `pair_overlap_penalty_bounded` (tối ưu kiểu Mojo trong Rust thuần), cân bằng 50/50 đội uniform & Cavity-Guided `30×8`, CSR `TrackerSnapshot` không cấp phát lặp, `GLS-Backed Pocket LNS`, và **Persistent-Weight Stage 3 + `S3 RAZOR-RALLY`** hội tụ tổng lực ở vùng siêu sát đích.
- **Trajectory Early-Stop `BAIL-TRAJ` V5.4:** Sửa triệt để lỗi reset `loss_stall` giả từ micro-step Stage 3 (`min_step_for_loss`), bổ sung cắt phẳng `Z3-FLAT` (`6.5s / 8.5s`), `Z3-HIGH-JAM` (`gap > 110 mm`), `Z3-ETA`, đồng thời mở kiên nhẫn tầng dao cạo (`rem_gap ≤ 21 mm`) giúp **bảo toàn 100% toàn bộ kỷ lục (`0` mất bộ)** và cắt hơn **`-345s`** đuôi chờ trên 129 file!

### Bảng điểm kiểm chứng (`--time 110 --threads 10 --seed 42`, 100% `CheckerF64` PASS)

| Chỉ số | **`val_30` (30 file khóa cứng)** | **`val_100` (100 file khóa cứng)** | **Gộp `val_130` (129 file unique)** |
|---|---:|---:|---:|
| **Tổng số bộ (`Σn`)** | **`466` bộ** (`+5` vs `249bcff`, `25/30` thắng `(N→Speed)`) | **`1,876` bộ** (`+4` vs V3.0, **`+89` vs `bench_val_100`, `95W/5L` `(N→Speed)`**) | **`2,336` bộ** (`0` mất bộ) |
| **Hiệu suất TB (`Mean Util`)** | **`79.127%`** (`n_20s = 465`, `n_110s = 466`) | **`81.775%`** (`n_20s = 1,871`, `99.73%`) | **`81.184%`** |
| **Tổng Waste Area (`ΣWA`)** | **`56,356,775 mm²`** | **`164,023,775 mm²`** (`-33.58M mm²` vs `bench`) | **`218,449,469 mm²`** |
| **Tổng / TB `best_time_s`** | **`210.0s`** (`7.00s/file`) | **`835.9s`** (`8.36s/file`) | **`1,043.9s`** (`8.09s/file`) |
| **Tổng / TB / Max `stop_t`** | **`513.3s`** (`17.11s`, **`-38.9s`** vs V4.2) | **`1,919.0s`** (`19.19s`, **`-305.1s`** vs V4.2, max **`78.72s`**) | **`2,423.4s`** (`18.79s`, **`-345.5s`** vs V4.2, max **`79.77s`**) |
| **Đuôi chờ `stop_t − best_t`** | TB **`10.11s`**, trung vị **`7.46s`** | TB **`10.83s`**, trung vị **`7.68s`** (`75/100 ≤ 10s`) | Giảm **`-24%`** đuôi chết |
| **Hậu kiểm `CheckerF64`** | **`30/30 PASS`** (`min_gap 1.0046 mm`) | **`100/100 PASS`** (`min_gap 1.0043 mm`) | **`129/129 PASS`** (`0` vi phạm) |

- **Báo cáo `val_30`:** [reports/val30_thoai_110s.csv](reports/val30_thoai_110s.csv) · [reports/showdown_val30_110s.md](reports/showdown_val30_110s.md) · [reports/showdown_val30_30s.md](reports/showdown_val30_30s.md)
- **Báo cáo `val_100`:** [reports/val100_thoai_110s.csv](reports/val100_thoai_110s.csv) · [reports/val100_thoai_110s.md](reports/val100_thoai_110s.md) · [reports/val100_deep_analysis.md](reports/val100_deep_analysis.md)
