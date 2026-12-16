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

## 5. Kiến trúc `Thoai V4.2` & Kết quả Benchmark `val_30` / `val_100` (0% Overfit Đề Ẩn)

Nhánh **`Thoai`** xây dựng độc lập từ nền sạch `d5813bc` theo hướng tối ưu hình học & động học thuần túy (**0 đặc trưng hình dáng tập train**, an toàn tuyệt đối trên đa giác 256 đỉnh, hình tròn và thanh nghiêng đề ẩn):

- **Exact Bounds & Fast Feasibility:** Diện tích bù `+0.5 mm` chuẩn xác từ `shape_cd`, chặn trên định lý Groemer/Thue cho đề tròn đồng bán kính, và kiểm tra bất khả thi 720 góc (`< 5 ms`).
- **Interlocking Cluster, Ribbon-Complement & Parallel Warm-Start Pool:** Ghép cặp chéo trái–phải `(A, B)`, chồng mảnh cong `0°` (`((((`), tổ hợp cột bù khổ dọc `W = 1500 mm` cho bài mảnh lớn (`n_ub_eff ≤ 16`), chạy song song 6 chế độ Cluster BLF + `repack_tail_blf` (mở khóa trọn vẹn trên `m_cands[0]`), hủy sớm nhánh Step 2 khi đã chạm `n_ub_eff`, và 3-Tier Team Scaling.
- **Cavity-Guided GLS, Ultra-Razor Burst & Sub-mm Stage-3 Finish:** Kết hợp cân bằng 50/50 giữa đội thuần uniform và đội lấy mẫu theo lưới hốc trống `30×8` (`Cavity-Guided`), tái sử dụng `TrackerSnapshot` phẳng CSR không cấp phát lặp trên heap, gom lực `RAZOR-RALLY` (kể cả đội 3 luồng) và ép vi bước dưới `1 mm` khi cách đích `≤ 15 mm`.
- **Adaptive Sub-mm `BAIL-TRAJ` V4.2:** Neo tiến độ thích nghi theo khoảng cách còn lại (`eff_min_imprv`), cắt tức thời các mức `n+1` phẳng vô vọng (`Z0-HOPELESS 2.4s`, `Z1-FLAT 3.4s`, `Z2-FLAT 5.0s`), đồng thời mở kiên nhẫn cho vùng siêu sát đích (`rem_gap ≤ 14.5 mm`).

### Bảng điểm kiểm chứng (`--time 110 --threads 10 --seed 42`, 100% `CheckerF64` PASS)

| Chỉ số | **`val_30` (30 file khóa cứng)** | **`val_100` (100 file khóa cứng)** | **Gộp `val_130` (129 file unique)** |
|---|---:|---:|---:|
| **Tổng số bộ (`Σn`)** | **`466` bộ** (`+5` vs `249bcff`, `25/30` thắng `(N→WA→T)`) | **`1,876` bộ** (`+4` vs V3.0, **`+89` vs `bench_val_100`, `69W/31T/0L`**) | **`2,336` bộ** |
| **Hiệu suất TB (`Mean Util`)** | **`79.127%`** (`n_20s = 466`, `100%`) | **`81.775%`** (`n_20s = 1,871`, `99.73%`) | **`81.184%`** |
| **Tổng Waste Area (`ΣWA`)** | **`56,356,775 mm²`** | **`164,023,775 mm²`** (`-1.20M mm²` vs V3.0) | **`218,449,469 mm²`** |
| **Tổng / TB `best_time_s`** | **`146.8s`** (`4.89s/file`) | **`804.4s`** (`8.04s/file`) | **`949.1s`** (`7.36s/file`) |
| **Tổng / TB / Max `stop_t`** | **`552.2s`** (`18.41s`, max `67.25s`) | **`2,224.1s`** (`22.24s`, max `101.58s`) | **`2,769.0s`** (`21.46s`) |
| **Hậu kiểm `CheckerF64`** | **`30/30 PASS`** (`min_gap 1.0046 mm`) | **`100/100 PASS`** (`min_gap 1.0043 mm`) | **`129/129 PASS`** (`0` vi phạm) |

- **Báo cáo `val_30`:** [reports/val30_thoai_110s.csv](reports/val30_thoai_110s.csv) · [reports/showdown_val30_110s.md](reports/showdown_val30_110s.md) · [reports/showdown_val30_30s.md](reports/showdown_val30_30s.md)
- **Báo cáo `val_100`:** [reports/val100_thoai_110s.csv](reports/val100_thoai_110s.csv) · [reports/val100_thoai_110s.md](reports/val100_thoai_110s.md) · [reports/val100_deep_analysis.md](reports/val100_deep_analysis.md)
