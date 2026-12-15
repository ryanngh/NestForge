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
File chạy: `.\target\release\nestforge.exe` *(khuyến nghị bật `target-cpu=native` để tận dụng AVX2/FMA như Mac/Linux)*

### MacBook (Apple Silicon M1–M5) / Linux
```bash
RUSTFLAGS="-C target-cpu=native" cargo build --release
```
File chạy: `./target/release/nestforge`

---

## 2. Bốc Random `<K>` File Từ `dataset/dataset/`

Thay `<K>` bằng số file muốn test (hoặc dùng luôn bộ cố định ở `dataset/test/val_30` và `dataset/test/val_100`):

### Windows (PowerShell)
```powershell
New-Item -ItemType Directory -Force -Path in_rand, out_rand | Out-Null
Get-ChildItem dataset\dataset\*.json | Get-Random -Count <K> | Copy-Item -Destination in_rand\
```
*(Muốn cố định bộ random để đối chiếu giữa 2 máy: thêm `-SetSeed 42` sau `Get-Random -Count <K>`.)*

### MacBook / Linux
```bash
mkdir -p in_rand out_rand
python3 -c "import glob, random, shutil; random.seed(42); [shutil.copy(f, 'in_rand/') for f in random.sample(sorted(glob.glob('dataset/dataset/*.json')), <K>)]"
```

---

## 3. Hướng dẫn Chạy Tối Ưu (Set `--time`, `--threads`, Xuất cả JSON & CSV)

> **Gợi ý chọn tham số tối ưu:**
> - **Chạy thi / lấy điểm `n` cao nhất (khuyến nghị):** chạy tuần tự 1 file/lượt với `--time 110` và ăn trọn số luồng máy (**Windows 8C/16T:** `--threads 16`; **MacBook M5 10-core:** `--threads 10`). Với tối ưu bailout mặc định, thời gian thực tế chỉ ~30s/file trên `val_30` nhưng đạt `461` bộ (cao hơn `460` khi chạy 4 luồng).
> - **Benchmark nhanh nhiều file:** giảm `--time 30` và chia `--threads 4 --jobs 4` (Windows) hoặc `--threads 5 --jobs 2` (Mac).

### 3.1. Chạy 1 file → xuất JSON vào folder
```powershell
# Windows (tối ưu thi thật)
.\target\release\nestforge.exe dataset\test\val_30\set_000294.json out_rand\set_000294.json --time 110 --threads 16
```
```bash
# MacBook (tối ưu thi thật)
./target/release/nestforge dataset/test/val_30/set_000294.json out_rand/set_000294.json --time 110 --threads 10
```

### 3.2. Chạy cả folder → tự động xuất cả JSON lẫn `results.csv` vào trong `out_rand/`
Chạy `batch <IN_DIR> <OUT_DIR>` sẽ tự động xuất **cùng lúc**:
1. Toàn bộ file nghiệm **`.json`** vào thư mục `<OUT_DIR>/`
2. File **`<OUT_DIR>/results.csv`** (ví dụ `out_rand/results.csv`, có thể đổi bằng `--out-csv <đường_dẫn.csv>`) chuẩn 15 cột (3 cột mốc thời gian tự đổi theo `--time`, mặc định với `--time 110` là `n_20s, n_60s, n_110s`; với `--time 30` là `n_6s, n_18s, n_30s`): `file, n_types, pieces_per_set, n_ub, n_ub_eff, n_lbf, n_<20%T>s, n_<60%T>s, n_<T>s, best_time_s, total_time_s, wa_mm2, util_pct, min_gap_mm, checker_ok`

#### Windows (PowerShell)
```powershell
# Tối ưu chất lượng (chạy tuần tự từng file, mỗi file ăn full 16 luồng — giống thi thật)
.\target\release\nestforge.exe batch dataset\test\val_30 out_rand --time 110 --threads 16

# Benchmark nhanh song song 4 file cùng lúc
.\target\release\nestforge.exe batch dataset\test\val_100 out_rand --time 30 --threads 4 --jobs 4
```

#### MacBook (M5 10-core) / Linux
```bash
# Tối ưu chất lượng (tuần tự từng file, full 10 nhân — giống thi thật)
./target/release/nestforge batch dataset/test/val_30 out_rand --time 110 --threads 10

# Benchmark nhanh song song 2 file cùng lúc
./target/release/nestforge batch dataset/test/val_100 out_rand --time 30 --threads 5 --jobs 2
```
*(Có thể thêm `--out-csv <tên.csv>` để đổi tên file CSV, hoặc `--out-md <tên.md>` nếu muốn xuất thêm bảng Markdown.)*

---

## 4. Hậu kiểm Output JSON (`verify`)
```powershell
# Kiểm tra 1 file
.\target\release\nestforge.exe verify dataset\test\val_30\set_000294.json out_rand\set_000294.json
```

---

## 5. Cấu trúc `dataset/` & Tối Ưu Tốc Độ Mặc Định

### 5.1. Cây thư mục Train / Test (đã tách sạch 0% trùng lặp)
```text
dataset/
├── dataset/            # Toàn bộ 1000 file gốc (set_000000..000999)
├── train/
│   ├── 800/            # Tập train 800
│   ├── in_remaining/   # Đề TRAIN sạch còn lại (0% trùng test)
│   └── out_clean/      # Nghiệm TRAIN sạch đã giải (0% trùng test)
├── test/
│   ├── val_30/         # 30 file TEST chuẩn khóa cứng (val_benchmark_30)
│   ├── val_100/        # 100 file TEST mở rộng khóa cứng (val_100)
│   └── val_130/        # 129 file TEST gộp
├── output_AI_PA1/      # Kết quả tham chiếu PA1
├── output_AI_PA2/      # Kết quả tham chiếu PA2
└── output_nonAI/       # Kết quả tham chiếu non-AI
```

### 5.2. Chạy thi Battle (`PA2 + ratio_bail 1.03 + cancel-on-win`)
Cả 3 tối ưu dưới đây đều **bật mặc định** trong binary release (không cần model ngoài hay env var):
1. **PA2 Adaptive Early-Bailout:** mô hình logistic 12 đặc trưng (train tại `ai_train/train_pa2.py`) nhúng cứng 13 hằng số trong `src/solver/gls.rs`.
2. **`ratio_bail` (`t >= 8s && ratio > 1.03`):** cắt sớm các mức `n` còn cách xa mục tiêu (`-15.1%` tổng thời gian trên `val_30` 110s với `0` file tụt `n`; `-15.4%` trên `val_100` 30s).
3. **Hủy dựng nghiệm sớm (`cancel-on-win`):** dừng ngay các team còn kẹt trong BLF/cluster ngay khi có team thắng mức `n` (`best_t` giảm `-22.6%` và `+2` bộ trên `val_100` 30s so với PA2 gốc).

```powershell
# Chạy 1 file thi (Windows 16 luồng — cấu hình tối ưu nhất)
.\target\release\nestforge.exe solve <INPUT_JSON> <OUTPUT_JSON> --time 110 --threads 16

# Chạy cả thư mục đề thi (tuần tự từng file, mỗi file ăn trọn 16 luồng)
.\target\release\nestforge.exe batch <INPUT_DIR> <OUTPUT_DIR> --time 110 --threads 16

# Tắt cả PA2 & ratio_bail nếu muốn chạy kịch kim toàn bộ --time
.\target\release\nestforge.exe solve <INPUT_JSON> <OUTPUT_JSON> --time 110 --threads 16 --no-bailout
```

*(Thử nghiệm PA1 DeepSets+MLP 113K đã được lưu trữ đầy đủ trên nhánh git `archive/pa1`.)*
