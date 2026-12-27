# DupScan

DupScan 是一款简体中文的 Windows x64 文件查重工具。它可以跨文件夹、跨磁盘查找重复文件，也能找出经过缩放的照片、改写过的文本和重新转码的视频。扫描和比对在本机完成。

**[下载独立版](https://github.com/prpr894/DupScanWindows/releases/download/v1.0.0/DupScan.exe)** · **[下载中文安装包](https://github.com/prpr894/DupScanWindows/releases/download/v1.0.0/DupScan_1.0.0_x64-setup.exe)** · [SHA-256 校验值](https://github.com/prpr894/DupScanWindows/releases/download/v1.0.0/SHA256SUMS.txt) · [最新版本](https://github.com/prpr894/DupScanWindows/releases/latest)

![DupScan 扫描结果界面，左侧显示重复文件组，右侧并排预览两张图片](docs/preview.png)

## 安装与使用

v1.0.0 提供两种运行方式。独立版下载后直接打开 `DupScan.exe`，安装包则将程序安装到当前用户账户。两者都需要 Microsoft Edge WebView2 Runtime。发布文件未使用代码签名证书，可在下载目录打开 PowerShell，用下列命令计算已下载文件的 SHA-256，并与上方校验值核对。

```powershell
Get-FileHash -Algorithm SHA256 -Path .\DupScan*.exe
```

### 选择扫描模式

| 想找的文件 | 选择 | 判断依据 |
| --- | --- | --- |
| 改过文件名、移过目录的相同副本 | 精确重复 | 文件大小与完整 BLAKE3 摘要 |
| 缩放或重新压缩的照片 | 相似内容 → 图片 | 画面感知哈希和近纯色图的色差 |
| 换行、编码不同或局部修改的文档、源代码 | 相似内容 → 文本 | 统一换行后按字符计算编辑距离 |
| 重新转码或调整分辨率的视频 | 相似内容 → 视频 | 按时间顺序比较五帧画面 |

相似度阈值默认为 85%，可在 50% 至 100% 之间调整。只想找内容完全相同的文件时，请选择“精确重复”。**相似模式下即使得分为 100%，文件也可能存在差异。**

只有视频相似比对需要额外安装 FFmpeg。将 `ffmpeg.exe` 所在目录加入系统 `PATH` 后重启 DupScan。未检测到 FFmpeg 时，程序会跳过视频相似比对，仍可查找精确重复的视频。

### 从扫描到清理

1. **添加位置。** 拖入一个或多个文件夹，点击“添加”选择目录，或用键盘图标输入绝对路径。首次使用可以先选一个较小的目录。
2. **设置范围。** 选择扫描模式，在“过滤与性能”里设置文件大小、扩展名、排除目录和磁盘策略。扩展名忽略大小写，同时命中包含和忽略规则时优先忽略。
3. **检查结果。** 点击“开始扫描”。完成后可按文件名或路径搜索，按类型筛选，按可释放空间、大小、数量或相似度排序。选择组内文件与首项对照，或用文件夹图标在资源管理器中定位文件。
4. **选择副本。** 勾选的是准备移入回收站的文件。每组至少保留一份。“智能勾选”会替换已有选择，只处理当前筛选出的组。可按修改时间、路径长度或最高分辨率选择保留项。分辨率策略会跳过非图片组和尺寸未知的组。
5. **确认清理。** 核对确认框中的文件路径、数量、大小及筛选后不可见的勾选项，再点击“确认移入回收站”。成功和失败明细可在“操作记录”查看。

预计可释放空间按每组保留最大文件计算，实际勾选的总大小另行显示。移入回收站后文件仍会占用磁盘空间。相似组中的成员都与首项直接匹配，移走首项后该组会退出列表，建议重新扫描以确认剩余文件之间的关系。

### 取消、保存与恢复

取消扫描时，如果还没有确认任何匹配组，任务会直接结束。如果已有匹配组，DupScan 会暂停并显示组数和预计可释放空间。

![取消扫描时可选择继续扫描、放弃结果或保留结果](docs/cancel-choice.png)

- **保留结果**会结束任务，保留已经确认的匹配组。可以继续预览、勾选、清理或保存。扫描报告会标明停止阶段和已处理的候选文件数。
- **放弃结果**会结束任务并清空本次列表，原文件保持不变。
- **继续扫描**会从暂停处继续。按 Esc 或关闭弹窗可恢复打开弹窗前的状态。

| 如果你想 | 操作 | 下次打开时 |
| --- | --- | --- |
| 稍后查看完整或部分结果 | 点击“保存结果”，生成 `.dsres` | 用“加载存档”打开结果，重新勾选待处理文件 |
| 稍后接着扫描 | 先暂停，再点击“保存进度”，生成 `.dsprog` | 用“加载存档”恢复暂停状态，再点击“继续扫描” |

重新扫描、改变条件或退出应用前，请先保存需要保留的结果。清理后保存的列表仅含剩余匹配，报告仍保留原始发现数和空间统计。续扫会复核扫描范围、排除规则和已验证的文件身份。若文件发生变化，或需要纳入已扫目录中的新增文件，请重新扫描。

## 文件保护与隐私

- 扫描不会移动文件。执行清理前，程序会复核文件身份、属性、硬链接及所在目录。精确重复组还会重新计算保留项和待移入项的完整哈希。若无法确认有效保留项，会跳过整组。
- 清理使用 Windows 回收站。文件被占用、目标卷不支持回收或移动失败时会记录错误，不会自动改为永久删除。重要资料请保留独立备份。
- 两种发行版都在 `%LOCALAPPDATA%\com.dupscan.desktop` 保存运行数据。`index.sqlite` 缓存路径与文件指纹，`operations.jsonl` 记录清理时间、路径、大小和结果。
- 存档、索引和操作日志可能包含明文路径及其他文件信息。请妥善保管，仅加载可信存档。提交问题时请先遮盖截图和日志中的个人信息。

## 工作原理与限制

界面使用 React、TypeScript 和 TanStack Virtual。Tauri 2 负责桌面交互，Rust 扫描引擎通过 Rayon 调度任务，并使用 SQLite 缓存文件指纹。

```text
选择目录 → 枚举与过滤
              ├─ 精确重复 → 按大小分组 → 局部指纹 → 完整摘要
              └─ 相似内容 → 提取媒体特征 → BK 树筛选 → 计算相似度
                         ↓
              分组预览 → 人工确认 → 文件复核 → Windows 回收站
```

- **精确扫描。** 合并重叠的根目录。默认排除 `Windows`、`System Volume Information`、`$RECYCLE.BIN`、`node_modules` 和 `.git`，跳过零字节文件、链接、目录联接、系统及离线项。大小唯一的文件无需读取内容。超过 12 KiB 的同大小文件分别读取头、中、尾各 4 KiB，采样一致后再计算完整摘要。较小的文件一次读完，摘要可以复用。
- **图片。** 支持 JPG、PNG、WebP、BMP 和 GIF 首帧。大幅裁剪、旋转及近纯色内容都可能影响匹配。
- **文本。** 支持 UTF-8、GBK 等编码，单文件上限为 1 MiB。使用 SimHash 粗筛后再计算编辑距离，改写较多的文本可能漏检。预览最多显示 4,096 个字符。
- **视频。** 在时长的 10%、30%、50%、70%、90% 处抽帧，不比较音轨。剪辑、片头或变速可能影响匹配。`.ts` 按文本处理，`.mts` 和 `.m2ts` 按视频处理。
- **性能。** 自动模式下，所有所选卷都识别为 SSD 时并发读取，遇到机械硬盘或无法识别的设备时使用单线程。复扫仍会检查文件身份。缓存不可用时直接读取文件。结果列表使用虚拟滚动，但候选索引仍占用内存，扫描大量文件时可分批缩小范围。

## 从源码构建

在 Windows x64 上准备 Visual Studio C++ 构建工具与 Windows SDK、WebView2 Runtime、Node.js 及 npm、Python 3。以下 PowerShell 命令在仓库根目录运行。首次准备依赖需要联网。

```powershell
./scripts/bootstrap.ps1
. ./scripts/env.ps1
npm run tauri -- dev
```

`bootstrap.ps1` 准备项目内的 Rust MSVC 工具链、前端依赖和测试用 Python 包。在新终端中重新加载 `env.ps1` 即可使用该工具链。构建时该脚本还会映射 Rust 源码路径，减少可执行文件中出现本机工程路径的情况。`npm run dev` 仅启动 Vite，使用文件操作和回收站功能需要运行 Tauri 桌面应用。

构建独立版和中文 NSIS 安装包时执行以下命令。

```powershell
. ./scripts/env.ps1
npm run tauri -- build
```

构建输出位于 `src-tauri/target/release/`，安装包位于其 `bundle/nsis/` 子目录。完整验收中的 `scripts/package-check.ps1` 会检查安装包和内含程序，验证通过后将独立版、安装包和校验文件整理到 `src-tauri/target/release/artifacts/`。用户下载的发行文件统一放在 [GitHub Releases](https://github.com/prpr894/DupScanWindows/releases)。

## 测试与验收

完成开发环境准备后，在已登录的 Windows 图形桌面中运行完整验收。脚本会生成约 1 GiB 的基准文件和 20,040 个列表测试样本，运行 Rust 与前端检查、构建、WebView2 桌面测试、安装包校验和性能基准。测试输入、索引和截图保存在 `.sandbox_testdata/`。

> **运行前请注意**
>
> 完整验收会将一个专门创建的沙盒副本实际移入 Windows 回收站。它不会清空回收站，也不会执行安装向导。部分结果测试需要测试卷支持稀疏文件。

```powershell
./scripts/verify.ps1
```

若只需运行单元测试、集成测试及跳过实际回收操作的桌面测试，可按以下顺序执行。

```powershell
. ./scripts/env.ps1
python .sandbox_testdata/generate.py all
cargo test --locked --manifest-path src-tauri/Cargo.toml
npm test
npm run tauri -- build
npm run test:desktop -- exact media partial stress video archive
```

单独复现基准时，先生成样本并构建桌面应用，再运行以下命令。

```powershell
./.sandbox_testdata/benchmark.ps1 -Runs 5
node .sandbox_testdata/performance.mjs
```

`benchmark-series.json` 记录每轮新索引首扫和缓存复扫的分阶段耗时，`desktop-performance.json` 记录桌面端精确与相似模式的复扫数据，两者都保存在 `.sandbox_testdata/`。比较结果时请同时考虑磁盘类型、文件分布、系统文件缓存和后台负载。
