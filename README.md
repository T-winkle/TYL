<p align="center">
  <img src="apps/tyl-app/ui/src/shared/logo.svg" width="96" height="96" alt="TYL logo">
</p>

<h1 align="center">TYL · To Your Language</h1>

<p align="center">
  <strong>开箱即用的跨平台划词翻译工具</strong><br>
  选中文字，按下快捷键，译文就在眼前
</p>

<p align="center">
  <a href="https://github.com/T-winkle/TYL/actions/workflows/ci.yml"><img alt="CI" src="https://github.com/T-winkle/TYL/actions/workflows/ci.yml/badge.svg"></a>
  <img alt="Windows 10 / 11" src="https://img.shields.io/badge/Windows-10%20%2F%2011-4f64ad?logo=windows11&logoColor=white">
  <a href="#macos-预览版"><img alt="macOS 预览版" src="https://img.shields.io/badge/macOS-Preview-4f64ad?logo=apple&logoColor=white"></a>
  <img alt="Release beta" src="https://img.shields.io/badge/release-0.1.0--beta.10-4f64ad">
  <a href="LICENSE"><img alt="MIT License" src="https://img.shields.io/badge/license-MIT-263238"></a>
</p>

<p align="center">
  <a href="https://github.com/T-winkle/TYL/releases"><strong>下载最新版</strong></a>
  · <a href="#快速开始">快速开始</a>
  · <a href="#性能数据">性能数据</a>
  · <a href="#本地开发">参与开发</a>
</p>

TYL 是纯客户端应用，无法知道有多少用户在使用，如果你平时也用它查词或翻译，欢迎[ ⭐ Star 仓库](https://github.com/T-winkle/TYL)。谢谢！

<p align="center">
  <img src="assets/readme/tyl-light.png" width="49%" alt="TYL 浅色界面">
  <img src="assets/readme/tyl-dark.png" width="49%" alt="TYL 深色界面">
</p>

> [!IMPORTANT]
> 请从 GitHub Releases 下载，并使用对应版本的 `SHA256SUMS.txt` 核对发布包。Windows 未签名安装包首次运行可能出现 SmartScreen 提示。

## 为什么是 TYL

<p align="center">
  <strong>无需 Key　·　低延迟　·　低内存　·　剪贴板无污染</strong>
</p>

<p align="center">
  <sub>默认引擎开箱即用　/　UIA 取词中位约 4 ms　/　后台专用工作集约 30 MiB　/　剪贴板无取词记录</sub>
</p>


## 快速开始


从 [GitHub Releases](https://github.com/T-winkle/TYL/releases) 下载对应版本。

### Windows

启动后 TYL 静默驻留系统托盘：

1. 选中单词、句子或段落。
2. 按下 **Alt+T**。
3. 查看词典释义或译文，按需切换引擎、复制结果，或在可编辑区域替换原文。
4. 从托盘菜单进入设置或退出程序。
5. 支持「快捷键翻译」与「划词自动翻译」

> [!TIP]
> Windows 11 通常已经包含 WebView2 Runtime；系统缺失时，安装包会调用微软引导程序联网安装。

### macOS 预览版

Apple Silicon（M 系列）选择 `macos-arm64.tar.gz` 后缀的包，Intel Mac 选择 `macos-x86_64.tar.gz` 后缀的包。解压后将 `TYL.app` 移入「应用程序」。

TYL 启动后驻留菜单栏，默认快捷键为 **⌥ Option+T**。首次取词需要在系统设置中为 TYL 开启辅助功能权限。预览包使用 ad-hoc 签名，未经 Apple 公证，首次打开可能被 Gatekeeper 拦截。

## 核心体验

### 更友好的取词

- 开启「划词自动翻译」后，可在「设置 → 取词 → 忽略以下应用」中添加应用。Windows 选择 `.exe`，按进程名匹配；macOS 选择 `.app`，按 Bundle ID 匹配。忽略的应用不会触发自动取词，切回快捷键模式后仍可手动翻译。
- 优先使用 Windows UI Automation 读取选区，不触碰剪贴板。
- UIA 不可用时自动进入兼容通道，保存并恢复剪贴板多格式数据。
- 临时内容带 Ditto / Win+V 隐身标记，并通过序列号守卫避免覆盖第三方的新写入。
- 终端等高风险应用不模拟 `Ctrl+C`，避免向正在运行的命令发送中断信号。
- 自动清理首尾空白、连续空行和排版截断换行，同时保留自然段落、列表和代码缩进。

### 词典与文本翻译分离

- 单词优先展示独立词典卡片，支持英式、美式音标及发音。
- 选择本地 MDX 词库后，优先查原词和词库自带的跳转，未命中时尝试还原常见英文词形（如 running → run）。可关联多个 MDD 分卷，按需读取发音。
- 在线译文和在线词典的成功结果按服务、翻译方向和原文在内存中保留 2 分钟，最多 64 条。缓存不写入磁盘，手动重试会重新请求。
- 文本引擎按需启用、禁用和排序，首项作为默认引擎。
- 横向标签按需加载引擎，可记住上次查看的标签；纵向列表可并行展开全部，也可一次展开并请求一个引擎。


提供必应、有道、Yandex、金山、Google 和哔哩翻译等免 Key 引擎。也可在「设置 → 翻译 → 翻译引擎」点击「添加引擎」，选择服务类型并填写自己的密钥。

| 服务类型 | 所需配置 |
| --- | --- |
| OpenAI 兼容接口 | Base URL 或完整的 `/chat/completions` 地址、模型 ID、API Key |
| DeepL | API Key，自动识别 API Free 和 Pro |
| 腾讯云翻译（TokenHub） | TokenHub API Key、地域，使用 `hy-mt3-lite` |
| 百度翻译 | 通用文本翻译 API 的 APP ID 和密钥 |
| 有道智云 | 文本翻译服务的应用 ID 和应用密钥 |

翻译失败时可点「重新翻译」，只重试当前引擎，保留其他结果。免 Key 引擎在 30 秒内连续失败两次后暂停自动请求 30 秒，仍可手动重试。手动代理支持 HTTP 和 HTTPS，地址无效时会提示修正，禁止自动改为直连。

保存后引擎立即启用。测试连接会发送固定短句，可能消耗少量额度。自动兜底会跳过自备密钥的引擎，选择并行翻译时所有已启用的引擎都会收到原文。

DeepL、腾讯云、百度和有道智云的密钥保存在 macOS 钥匙串或 Windows 凭据管理器中，换电脑后需重新填写。OpenAI 兼容接口沿用原来的本地配置，分享 `settings.json` 前请移除其中的密钥。

> [!NOTE]
> 部分免 Key 引擎来自公开网页或移动端接口，不提供可用性 SLA，服务方调整后可能暂时不可用。需要稳定商用保障时，请配置正式 API 或自己的 OpenAI 兼容服务。

### 安全、克制的替换

- 替换前重新验证目标窗口、控件身份、可编辑状态和原始选区。
- 密码框、只读区域、终端以及无法安全确认的控件不会注入按键。
- 验证失败时保留译文供复制，不冒险覆盖未知内容。

### 低占用设计

- GPU 硬件加速默认关闭，优先降低显存与私有提交；需要更稳定的复杂动画时可开启。
- 弹窗隐藏 15 秒后请求 WebView2 LOW 内存级别，再次划词时恢复 NORMAL。

## 性能数据

<p align="center">
  <img src="assets/readme/performance.svg" width="100%" alt="TYL 性能概览：低延迟、低内存和轻量体积">
</p>

**内存口径：** 专用工作集约等于当前独占的物理内存；私有内存是独占承诺量，部分页面可能已换出；总工作集包含共享页面，多进程求和时可能重复统计。


## 本地开发

在 Windows 上，开始前先从托盘退出正在运行的旧版本，避免可执行文件被占用。

```powershell
npm --prefix apps/tyl-app/ui ci
npm --prefix apps/tyl-app/ui run check
npm --prefix apps/tyl-app/ui run build
cargo fmt --all --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
cargo build -p tyl-app
.\target\debug\tyl-app.exe
```

### macOS 本地构建

安装 Xcode Command Line Tools、Rust（rustup）和 Node.js 后，从仓库根目录运行：

```sh
npm --prefix apps/tyl-app/ui ci
(cd apps/tyl-app && ./ui/node_modules/.bin/tauri build -- --locked)
open target/release/bundle/macos/TYL.app
```

TYL 启动后驻留菜单栏。点击 TYL 图标可打开设置。如果图标被刘海遮挡，可以在 macOS 的菜单栏设置里隐藏不常用的项目。快捷键保存后立即生效，默认为 **⌥ Option+T**。首次使用时，在划词弹窗或「设置 → 取词」中点击「打开辅助功能设置」并启用 TYL。如果列表中没有 TYL，将小浮窗中的应用图标拖入列表并启用。也可以点击「在访达中显示 TYL」定位当前运行的 `TYL.app`。授权后，在「文本编辑」或其他提供辅助功能选区的应用中选中文字，再按快捷键。

macOS 本地构建使用 ad-hoc 签名。重新编译后，如果系统「辅助功能」里的 TYL 已开启，但应用仍提示授权，请从列表中移除旧条目，再添加并启用当前的 `TYL.app`。支持直接取词、词典、翻译、复制译文和朗读。剪贴板取词降级与原文替换目前由 Windows 后端提供。

CI 在 Windows x64、Apple Silicon Mac 和 Intel Mac 上运行工作区测试，并构建各平台的应用包。

### 界面预览

```sh
npm --prefix apps/tyl-app/ui run dev
```

打开 `http://localhost:1420/preview.html?case=dict&theme=dark`。`case` 可选 `dict` / `short` / `long` / `stacked` / `error`，设置页使用 `?page=settings&theme=light`。

```text
crates/
├── tyl-core/       平台无关契约、热键、定位与文本清理
├── tyl-platform/   Windows UIA、macOS AX、剪贴板与选区能力
└── tyl-cli/        取词与显示器诊断工具
apps/tyl-app/
├── src-tauri/      Tauri 壳、翻译引擎、设置与窗口生命周期
└── ui/             SolidJS 弹窗、设置页与回归预览
```

## 当前边界

- Windows 提供 x64 安装包和便携版。macOS 提供 Apple Silicon 和 Intel 预览版。
- 自绘编辑器应用暴露的 UIA 能力因版本而异；无法安全确认选区时，替换功能会拒绝执行，但复制译文仍然可用。
- 尚未提供自动更新。

## 致谢

TYL 在调研和实现过程中参考并受益于以下优秀的开源项目：

- [STranslate](https://github.com/STranslate/STranslate)：Windows 划词翻译、翻译服务接入与兼容性处理。
- [Pot](https://github.com/pot-app/pot-desktop)：跨平台划词翻译、多引擎组织与产品交互设计。
- [selection-hook](https://github.com/0xfullex/selection-hook)：跨应用选区读取、Windows UI Automation 与剪贴板恢复思路。

### 社区支持

感谢 [LINUX DO](https://linux.do/) 社区为独立开发者提供开放、真诚的交流与分享空间。
