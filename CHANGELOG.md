# Changelog

## [Unreleased]

### Added

### Changed

### Fixed

## [v0.5.9] - 2026-12-08

### Added
- 内嵌终端新增独立的等宽字体设置，不再跟随界面字体 (6f76537db)

### Changed

### Fixed

## [v0.5.8] - 2026-12-04

### Added
- 源码预览按识别到的语言着色：关键字、类型、字符串、常量、注释取主题的语法配色 (3110bf02c)

### Changed
- 「发送到」的最近投递目录由 settings.toml 改存 state.toml，遗留键随下次保存清除 (058d63e2c)
- 列表密度、列表分组、图标尺寸、文件夹外观与设备名改存 state.toml，遗留键随下次保存清除 (7404b05ad)
- 已存标签页由 config 目录移到 state 目录，旧文件不再读回 (7404b05ad)

### Fixed

## [v0.5.7] - 2026-12-03

### Added
- 空闲补索引在状态栏逐篇显示进度，结束时给出已索引与失败的条数 (2aa8633)
- 库内目录可重新索引：先登记子树内未登记文件，再增量索引整棵子树 (320fe9e)

### Changed
- 重新索引失败提示由底部提示行改到进度坞 (320fe9e)


## [v0.5.6] - 2026-12-02

### Added
- 新增 F3 用外部编辑器打开选中项，编辑器命令在设置页配置，留空回退 $EDITOR / $VISUAL (185306e)

### Fixed
- 修复保存的网页里重复打开的省略元素让跳过状态解不开，嵌套 `<head>` 的页面预览提示无可用内容 (631229e)


## [v0.5.5] - 2026-12-02

### Added
- kc add 新增 --index，导入后同步建索引；GUI 登记动作后空闲补索引，30 秒防抖并以 5 分钟周期兜底 (8237afbcb)

### Changed
- 导入、新建、移动等写路径只落记录，不再同步提取正文建索引 (8237afbcb)


## [v0.5.4] - 2026-12-02

### Added
- 新增内嵌终端面板，F4 在文件列表下方开合，右键菜单的终端项拆分内嵌与外置，外置终端绑定 Shift+F4 (2394ada85)


## [v0.5.3] - 2026-12-01

### Added
- 新增索引排除项：settings.toml 顶层的 index_exclusions 与内置工具缓存清单决定哪些路径不入知识库、
  不进索引；GUI 设置页在全局搜索排除项下方提供编辑入口，kc cleanup 清理排除路径的存量记录 (bee552157)


## [v0.5.2] - 2026-11-30

### Added
- kc search 支持 exts: 前缀按扩展名过滤，多扩展名逗号分隔取并集 (8cb74b64d)
- kc install noctalia 安装 noctalia 用户模板，把 noctalia 调色板渲染成 Knowcraft 主题；
  noctalia 一并纳入 kc install all、kc uninstall all 与 kc status (c3fd26406)

### Changed
- 文件信息去掉权限编辑，列表权限列只显示符号串 (4261d3044)
- 去掉 Ghostty 的 +new-window 特判与版本探测 (19854e485)


## [v0.5.1] - 2026-11-26

### Added
- doc-server 增加 list 子命令，列出支持的文档类型 (f4ef14c)


## [v0.5.0] - 2026-11-26

### Added
- 预览与索引支持演示文稿：`.pptx`/`.pptm`/`.ppsx`/`.potx` 与 `.ppt`/`.pot`/`.pps` 逐页渲染、翻页与缩放，
  正文与备注页文字进索引；标题取首张幻灯片的标题占位符 (430109bb5)


## [v0.4.1] - 2026-11-23

### Added
- 预览选中文字按类型提供打开、抓取与定位动作 (79fc16d)
- 动作菜单按库内外裁剪，导入导出改为内建 (2f12b1a)
- 相关文献面板可开关：头部图标与 Ctrl+Alt+R (c5e2f33)

### Changed
- 清理已移除的更新通道残留配置键 (7ac3232)
- 布局、侧栏与预览控件的状态改存 state.toml，settings.toml 只保留配置页选项 (deb5391)
- 移除 columns_show_sizes、columns_mirror_selection、single_click_previews 三个没有写入点的设置键 (deb5391)


## [v0.4.0] - 2026-11-22

### Added
- 新增相关文献推荐：core 检索接口、预览面板与 CLI 子命令 (188121a)

### Changed
- 桌面集成的可执行路径不再解析符号链接 (97f6a15)

### Fixed
- 修复无 gvfs 环境下可移动设备不出现在 Send to 菜单 (041cda7)
- 文件选择窗口固定 app_id，并回落空标题 (e733c0f)


## [v0.3.1] - 2026-11-21

### Changed
- 文档与 CLI 帮助的 doc-server 表述改为对接 edoc-tools
- 设计文档按 edoc-tools 现状重写，命令表按实现列出
- AGENTS.md 补上 CLI 分组顺序与数据目录的实际结构
- README 功能描述追平实现，致谢表补上 edoc-tools


## [v0.3.0] - 2026-11-20

### Added
- 新增 kc doc-server 子命令接管 pdf-tools 后端 (228702c)
- 新增 kc init 子命令生成 shell 补全脚本 (9bb539a)
- 添加标签支持分隔符批量输入与实时预览 (4d8ee94)

### Changed
- 清理 clippy 警告并移除未接线的更新通道 (d4c239b)
- kc launch 改为 run 并支持 --ai，修复移动对话框库外空白 (826afda)

## [v0.2.2] - 2026-11-16

### Added
- 新建按钮改为菜单，增加新建日期文件夹 (d6d7c99)
- 摘要弹窗支持 Esc 与关闭按钮 (d645160)

### Changed
- 发布流程从 CHANGELOG 抽取 release note (b07f012)

## [v0.2.1] - 2026-11-15

### Added
- 新增 Hermes 文档摘要原型，预览抽屉可生成并查看摘要 (3ee014d)
- 摘要改用 TextView 显示，可选中复制并导出为笔记 (7e2896c)

### Changed
- 统一 settings.toml：core 字段留顶层，GUI 偏好移入 [gui] (0c71eaa)
- 库外文件删除改走系统回收站 (d9718de)

[Unreleased]: https://github.com/yangyingchao/knowcraft/compare/v0.5.9...HEAD
[v0.5.9]: https://github.com/yangyingchao/knowcraft/compare/v0.5.8...v0.5.9
[v0.5.8]: https://github.com/yangyingchao/knowcraft/compare/v0.5.7...v0.5.8
[v0.5.7]: https://github.com/yangyingchao/knowcraft/compare/v0.5.6...v0.5.7
[v0.5.6]: https://github.com/yangyingchao/knowcraft/compare/v0.5.5...v0.5.6
[v0.5.5]: https://github.com/yangyingchao/knowcraft/compare/v0.5.4...v0.5.5
[v0.5.4]: https://github.com/yangyingchao/knowcraft/compare/v0.5.3...v0.5.4
[v0.5.3]: https://github.com/yangyingchao/knowcraft/compare/v0.5.2...v0.5.3
[v0.5.2]: https://github.com/yangyingchao/knowcraft/compare/v0.5.1...v0.5.2
[v0.5.1]: https://github.com/yangyingchao/knowcraft/compare/v0.5.0...v0.5.1
[v0.5.0]: https://github.com/yangyingchao/knowcraft/compare/v0.4.1...v0.5.0
[v0.4.1]: https://github.com/yangyingchao/knowcraft/compare/v0.4.0...v0.4.1
[v0.4.0]: https://github.com/yangyingchao/knowcraft/compare/v0.3.1...v0.4.0
[v0.3.1]: https://github.com/yangyingchao/knowcraft/compare/v0.3.0...v0.3.1
[v0.3.0]: https://github.com/yangyingchao/knowcraft/compare/v0.2.2...v0.3.0
[v0.2.2]: https://github.com/yangyingchao/knowcraft/compare/v0.2.1...v0.2.2
[v0.2.1]: https://github.com/yangyingchao/knowcraft/compare/v0.2.0...v0.2.1
