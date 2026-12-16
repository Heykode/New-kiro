# Kiro.rs 自维护合并执行表

2026-12-17 · Heykode/kiro-rs · 基线 [ZyphrZero v0.9.11](https://github.com/ZyphrZero/kiro.rs/tree/9e7718383f0c2c5c2cc4649d885f20873dcaa8a2)。本表是一次合并的实际交付范围。保留原项目历史和 [MIT 授权](../LICENSE)。

“移植”表示取了特定提交的部分实现并适配当前版本；“实现”表示参考功能另行编写；“保留”表示原版已有。表内结果均为代码及本地验证，不代表服务器已更新。

| 编号 | 功能 | 结果 | 使用入口、验收口径及限制 |
|---:|---|---|---|
| 01 | Builder ID 模型查询 | 移植 | 按账号来源和已存 Profile 选择模型查询参数，兼容缺来源字段但有默认值的旧 IdC 导入。没有依据时不猜测类型。 |
| 02 | 余额、模型查询分离 | 移植 | 余额沿用所选域名与原有逻辑；列表失败不修改余额。企业真实 Profile、API Key 分别测试。 |
| 03 | 模型错误分类 | 移植 | Invalid profileArn 明确显示为模型查询问题，不误报余额失败。 |
| 04 | 账号分组 | 移植 | 手动添加保留原入口；JSON、KAM 平铺和嵌套格式、Social 与 IdC 登录可预选分组。未选时保留导入文件分组，重登不改组。 |
| 05 | 账号模型目录对比 | 实现 | 凭据管理 → 模型对比与 Key 预览。列出模型覆盖数量、各账号目录与新鲜度，支持搜索。 |
| 06 | 按客户端 Key 预览 | 实现 | 仅按 Key 分组和已缓存模型做预览。提示空分组；停用、冷却、过期和未知目录不计入，不能据此推断实际对话成功。 |
| 07 | 模型目录同步 | 保留并扩展 | 新增、启动预热和缓存失效沿用原逻辑。按当前分组重新取并集；打开预览只读本地，显式选择账号时才查询上游。无额外后台批量轮询。 |
| 08 | 余额窗口模型列表 | 实现 | 余额详情底部显示目录，区分未缓存、空列表和过期。 |
| 09 | 单账号缓存率 | 保留并标注 | 凭据卡片与列表均显示；默认 24 小时，可切 7 天、30 天。展开看读写 Token；无样本显示 —，有样本零命中显示 0%。 |
| 10 | 全池加权缓存率 | 保留并标注 | 先合计再相除：读取 /（普通输入 + 写入 + 读取）；不计输出。网关估算，非上游账单。 |
| 11 | 账号池仪表盘 | 移植 | 每 5 秒读本地统计：总数、启用数、可用数、总余额、预估时长、今日消耗、RPM、调度模式。 |
| 12 | 账号消耗与请求拆分 | 移植 | 每账号今日调用与积分、最近 60 秒消耗、成功及失败 RPM；池级速度按 5 分钟平滑。 |
| 13 | 余额时效 | 移植 | 区分 5 分钟内新鲜、上次余额、未知；估算包含上次余额并提示，不将旧余额当作新查询。 |
| 14 | 日报与月报 | 实现 | 仪表概览 → 用量报表。按账号或客户端 Key，显示调用、失败、输入输出、读取、估算命中率和 Credit。按服务端自然日，仅汇总留存记录，近 31 天窗口外的月份可能不完整。无新账本、无历史回填。 |
| 15 | 402 额度耗尽 | 移植 | 兼容嵌套 error.code 和小写命名空间，普通计费错误不能直接判定为额度耗尽。 |
| 16 | 429 来源 | 实现 | 后台区分本地网关与上游限流，保留状态码和 Retry-After。 |
| 17 | 账号保护 | 保留并扩展 | 原版 RPM 限制、429 冷却、明确停用识别、额度告警保留。凭据管理新增站内提示，可一键筛选冷却或停用。 |
| 18 | 模型查询止损 | 实现 | 明确停用 403 立即停止，清理旧目录，开启识别时停用账号。普通 403、400 和 429 不判成停用。已停用、冷却中及排队期间被暂停的账号不再发出新目录查询。 |
| 19 | 减少重复查询 | 实现 | 模型弹窗在窗口重新聚焦或断网重连时不主动重发。无自动解封或规避限制功能。 |
| 20 | 响应头、流静默超时 | 实现 | 配置文件 upstreamReadTimeoutSecs 管理响应头；upstreamStreamIdleTimeoutSecs 为正文读取静默上限，示例 600 秒。省略或 0 跟随原值；受连接及总时限共同约束。配置变更需重启。 |
| 21 | 图片压缩结果缓存 | 实现 | 仅缓存成功缩图的输出，按内容和处理参数区分。内存最多 16 项，每项不超过 512 KiB，120 秒失效，下次处理时清理。 |
| 22 | 配置原子保存 | 移植 | 配置、客户端 Key、分组、代理池和余额缓存使用同目录临时文件替换；Unix 保留已有权限，新建默认 0600。 |
| 23 | 损坏状态文件备份 | 移植 | 客户端 Key、分组和代理池 JSON 损坏先隔离原件再初始化；权限或 I/O 错误不覆盖原件。主配置解析失败仍停止启动。 |
| 24 | 独立更新源 | 实现 | Compose 默认从本仓库构建。在线更新目标为 Heykode/kiro-rs；未发布私有 Release 前使用源码构建并关闭自动更新。 |

## 来源与取舍

| 仓库 | 原始提交 | 合并方式 |
|---|---|---|
| Lyozc/kiro-rs-lyozc | [bca40074](https://github.com/Lyozc/kiro-rs-lyozc/commit/bca400746844dfe65c7a3e5bf8e3c89c0e6f269c) · [27bf4d76](https://github.com/Lyozc/kiro-rs-lyozc/commit/27bf4d76577fac6d59da58a1d5ddf4993da1e01d) | 移植模型逻辑、报错和分组控件；不强制改动余额域名。 |
| mems-code/kiro.rs | [1a388ab2](https://github.com/mems-code/kiro.rs/commit/1a388ab296976d2163dab8957ab50fae1f9c600a) · [1713591a](https://github.com/mems-code/kiro.rs/commit/1713591ab2894120e5a2526c0ca52076e273c963) | 参考旧格式兼容和报表，使用原有用量聚合接口。 |
| claywong/kiro.rs | [de522d1c](https://github.com/claywong/kiro.rs/commit/de522d1cc32e837f24886f1f73ca03845193224b) | 移植 402 识别和回归测试。 |
| zc-zhangchen/kiro.rs | [e5a7c4b5](https://github.com/zc-zhangchen/kiro.rs/commit/e5a7c4b59a044d44f873611d4ba4ae19f7f7dc34) · [5ee5317b](https://github.com/zc-zhangchen/kiro.rs/commit/5ee5317bbbcf75a4b62f97674f14b95104508bd7) · [69870df3](https://github.com/zc-zhangchen/kiro.rs/commit/69870df3437f6d241783efcefe542ab919fd1116) · [bccd3cb8](https://github.com/zc-zhangchen/kiro.rs/commit/bccd3cb81bef08373530a49cf87369ec7b6fc69a) | 移植仪表盘及文件处理；429 基于现有 is_local 适配。 |
| 2ue/kiro.rs | [6f1efbac](https://github.com/2ue/kiro.rs/commit/6f1efbac559a4299349d7e9064757ada0e94a76b) · [e28536e5](https://github.com/2ue/kiro.rs/commit/e28536e520437e10475e45721d603464a4c6e359) · [52f354b8](https://github.com/2ue/kiro.rs/commit/52f354b85e5d04de6044deebda847a6986ce17c7) | 参考不同身份回归矩阵与目录对比设计。 |
| TsinHzl/kiro2cc-proxy | [f04f43c1](https://github.com/TsinHzl/kiro2cc-proxy/commit/f04f43c12391a49174fe77f9d1f05e940619368f) · [c4cc719e](https://github.com/TsinHzl/kiro2cc-proxy/commit/c4cc719e2878f4d589caff21b6888c0599f04565) | 参考 Key 模型预览与余额弹窗。 |
| NevinXuHui/kirors-0918 | [a4c56fc3](https://github.com/NevinXuHui/kirors-0918/commit/a4c56fc316c0f99c449ababa2ceb00bffa59f137) | 参考按接口隔离的测试思路。 |
| zhouyu123666/kiro.rs-admin | [4ff7a853](https://github.com/zhouyu123666/kiro.rs-admin/commit/4ff7a85394a4d4aa2555a6779c29cb0c74c87a68) | 参考静默超时与响应头时限的分离。 |
| ykn1002/kiro.rs | [ef421f8e](https://github.com/ykn1002/kiro.rs/commit/ef421f8e7e4d1aedf922dbb3e7b65a8ed6bcda8c) | 参考图片压缩结果复用。 |

## 验证记录

- Rust：`cargo test --locked --offline` 通过 1,305 项，0 失败，4 项按项目设置忽略；`cargo check --locked --offline --no-default-features` 通过。
- 管理端：生产构建通过；缓存统计、目录过滤和日期边界 7 项单测通过。Chrome 模拟数据回归 16 项通过，包括 320 / 390 像素宽度、Key 分组和日月报切换，无页面错误和意外请求。
- `docker compose config --quiet` 通过。未发布镜像、未在 16 核生产环境部署；未访问真实 Kiro 账号或更改成本账本。真实上游返回、New API 内网链路与长时间流式调用需在正式切换时另行确认。
