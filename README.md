# 每日壁纸 (Daily Wallpaper)

轻量级跨平台 **4K 桌面与锁屏壁纸管理工具**，基于 **Rust + GPUI 0.3.0** 构建，支持 **Windows / macOS / Linux**，无广告、零遥测，暖中性通透画廊界面。

![每日壁纸预览](docs/screenshots/preview-light.jpg)

## 界面预览

| 大图预览与磨砂右键菜单（浅色） | 多源瀑布流图库 |
| :---: | :---: |
| ![大图预览与磨砂右键菜单](docs/screenshots/preview-light.jpg) | ![多源瀑布流图库](docs/screenshots/waterfall.jpg) |
| **分类设置与网络代理** | **深色主题** |
| ![分类设置与网络代理](docs/screenshots/settings.jpg) | ![深色主题](docs/screenshots/preview-dark.jpg) |

## 平台支持

| 平台 | 窗口材质 | 桌面壁纸 | 多屏独立 | 锁屏 | 开机自启 | 网络栈 |
| --- | --- | --- | --- | --- | --- | --- |
| **Windows 10/11** | Mica 通透 | COM `IDesktopWallpaper` | ✅ | WinRT `LockScreen` | 注册表 `Run`（常驻托盘释放显存） | 原生 `WinHTTP` 连接池 |
| **macOS** | Blurred 磨砂 | AppleScript (`System Events`) | ✅ | 跟随桌面（Sonoma+） | `LaunchAgents` | `ureq 3`（读取 `scutil --proxy`） |
| **Linux** | 标准窗口 | GNOME / KDE / Cinnamon / Xfce / Hyprland / Sway / `feh` / `nitrogen` | ✅ (`feh`) | GNOME / KDE | XDG `autostart` `.desktop` | `ureq 3`（读取环境变量代理） |

## 核心特性

- **10 大精选图源**（可在 **设置 → 图源管理** 中自由开关，「多源聚合」同步遵循启用列表）：
  - **每日图源**：Windows 聚焦（多批次并发 + `640×360` 轻量缩略图分页）、必应每日一图、NASA 影像库、向日葵实时地球（2×2 卫星切片合成）
  - **更多图源**：Wallhaven（排序/分类/分页）、Unsplash 精选、彼岸图网（公开高清预览，点击标题直达官网）、故宫博物院（自动解析详情页最高 4K 分辨率）、维基精选风光、多源聚合
- **渐进式瀑布流 & 触底自动翻页**：3/4 列自适应排版、元数据返回即渲染卡片框架、后台 8 并发流式加载缩略图，滑到底部自动加载下一页。
- **网络代理模式**：应用内一键切换 **跟随系统 / 仅海外代理 / 强制直连**。
- **收藏、屏蔽与清理**：收藏夹与「不喜欢」黑名单，自动清理旧图时保护收藏与当前桌面/锁屏壁纸。
- **外观与设置**：浅色 / 深色双主题（暖中性灰白/深炭灰 + 暖赤陶点缀 + 半透明磨砂层次）、自定义保存目录与保留时长。
- **快捷键**：
  - `Ctrl + B`（macOS: `Cmd + B`）：设为桌面背景
  - `Ctrl + L`（macOS: `Cmd + L`）：设为锁屏界面
  - `Ctrl + S`（macOS: `Cmd + S`）：收藏 / 取消收藏
  - `Backspace`：标记为不喜欢并切换下一张
  - `G`：切换瀑布流 / 大图预览
  - 滚轮 / 方向键：大图预览中上下切换（与桌面解耦，右键菜单设置桌面/锁屏）
  - `Esc`：关闭右键菜单 / 返回预览

## 下载与安装

前往 [Releases 页面](https://github.com/syscryer/daily-wallpaper/releases) 下载对应平台的预编译安装包：

- **Windows (x86_64)**：下载 `daily-wallpaper-windows-x86_64.zip`，解压后直接运行 `daily-wallpaper.exe`。
- **macOS (Apple Silicon arm64)**：下载 `daily-wallpaper-macos-aarch64.dmg`，双击打开后将 **`DailyWallpaper.app`** 拖入 `Applications` 即可。
  - 由于开源构建未做 Apple 开发者公证，**首次打开**如遇 Gatekeeper 提示「无法验证是否包含恶意软件」：
    1. 点击弹窗中的 **「完成」**（不要点「移到废纸篓」），然后到 **系统设置 → 隐私与安全 → 仍要打开**；
    2. 或在终端执行一行命令清除隔离标记：
       ```bash
       xattr -dr com.apple.quarantine /Applications/DailyWallpaper.app
       ```
- **Linux (x86_64)**：下载 `daily-wallpaper-linux-x86_64.tar.gz`，解压后运行 `./daily-wallpaper`。

## 构建与运行

### 环境要求
- Rust `1.100.1`（已通过 `rust-toolchain.toml` 固定）

### Linux 编译依赖（Ubuntu / Debian）
```bash
sudo apt-get update && sudo apt-get install -y \
  build-essential pkg-config cmake \
  libfontconfig1-dev libfreetype6-dev \
  libwayland-dev libxkbcommon-dev libxkbcommon-x11-dev \
  libxcb1-dev libx11-xcb-dev libvulkan-dev libssl-dev
```

### 编译
```bash
cargo build --release
```

生成的可执行文件位于 `target/release/daily-wallpaper`（Windows 为 `daily-wallpaper.exe`，已嵌入图标）。

### 静默启动参数
```bash
daily-wallpaper --silent
```

## 开源协议

[MIT License](LICENSE) — 仅包含程序源码；壁纸内容版权归各图源及原作者所有。
