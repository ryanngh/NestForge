# NestForge — 2D Irregular Nesting Solver (IT Hackathon 2026)

Bộ giải tối ưu sắp xếp 2D không đều (**2D Irregular Nesting**) viết bằng Rust trên Collision Detection Engine `jagua-rs = "=2.0.0"` (`0 WA` qua hậu kiểm `CheckerF64`).

---

## 1. Build Rust (Windows & MacBook)

Yêu cầu: đã cài [Rust](https://rustup.rs/) (`cargo` / `rustc`).

### Windows (PowerShell)
```powershell
cargo build --release
```
File chạy: `.\target\release\nestforge.exe`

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

## 5. Cấu trúc `dataset/` & PA2 Adaptive Early-Bailout (Bật mặc định)

### 5.1. Cây thư mục Train / Test (đã tách sạch 0% trùng lặp)
```text
dataset/
├── train/
│   ├── in_remaining/   # Đề TRAIN sạch còn lại (0% trùng test)
│   └── out_clean/      # Nghiệm TRAIN sạch đã giải (0% trùng test)
└── test/
    ├── val_30/         # 30 file TEST chuẩn khóa cứng (val_benchmark_30)
    └── val_100/        # 100 file TEST mở rộng khóa cứng (val_100)
```

### 5.2. Chạy thi Battle (`NestForge v3 + PA2`)
PA2 (**Adaptive Early-Bailout**, mô hình hồi quy logistic 12 đặc trưng huấn luyện bất đối xứng `20×` tại `ai_train/train_pa2.py`) đã được **nhúng cứng 13 hằng số trực tiếp trong `src/solver/gls.rs`** và **tự động bật mặc định** (không cần file model rời bên ngoài, giảm `-35.4%` tổng thời gian chạy với `0` set bị mất trên `val_30` & `val_100`).

```powershell
# Chạy 1 file thi (Windows 16 luồng)
.\target\release\nestforge.exe solve <INPUT_JSON> <OUTPUT_JSON> --time 110 --threads 16

# Chạy cả thư mục đề thi (tuần tự từng file, mỗi file ăn trọn 16 luồng)
.\target\release\nestforge.exe batch <INPUT_DIR> <OUTPUT_DIR> --time 110 --threads 16

# Tắt PA2 early-bailout nếu muốn chạy kịch kim toàn bộ --time
.\target\release\nestforge.exe solve <INPUT_JSON> <OUTPUT_JSON> --time 110 --threads 16 --no-bailout
```

*(Thử nghiệm PA1 DeepSets+MLP 113K đã được lưu trữ đầy đủ trên nhánh git `archive/pa1`.)*
