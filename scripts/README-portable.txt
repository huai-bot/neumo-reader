拟物阅读 · 原生便携版
====================

使用方法
- 将压缩包解压到可写文件夹，运行 neumo-reader.exe。
- 支持 Windows 10/11 x64；不依赖 WebView2，不需要安装。
- portable.flag 是便携模式标记。设置、最近文件、阅读位置和批注保存在同目录的 data 文件夹。
- 搬到其他电脑时，保留整个软件文件夹及 data。
- 软件目录不可写时，程序改用 %APPDATA%\com.masu.neumo-reader 保存数据。

更新
- 退出阅读器，再用新版 neumo-reader.exe 替换旧程序，保留 portable.flag 和 data。
- 不要用空的 data 文件夹覆盖已有数据。

打开文件
- 在窗口中打开 Markdown 或纯文本文件，也可以把文件拖到窗口中。
- 便携版不登记 Windows 文件关联。

文件说明
- neumo-reader.exe       主程序
- portable.flag          便携模式标记
- data\                  首次运行后生成的配置、阅读记录和批注

快捷键
- Ctrl+O 打开文件，Ctrl+Tab 切换，Ctrl+F 查找，Ctrl+E 编辑原文，Ctrl+S 保存。
- 轻按 Alt+` 固定或关闭悬浮层；长按显示、松开隐藏。可在设置中修改热键。
- 悬浮层保持显示时，切换文件会即时显示新文件；各文件的阅读进度分别保存。
- 正文拖选后可复制、划线、高亮或写注释。按住 Ctrl 可继续加选。
- 原生排版支持常用的 HTML 标记；复杂的网页样式不会原样还原。

项目主页：https://github.com/huai-bot/neumo-reader
