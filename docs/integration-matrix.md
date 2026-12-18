# New kiro 合并执行表

2026-12-17 · Heykode/New-kiro · 基线 [ZyphrZero v0.9.11](https://github.com/ZyphrZero/kiro.rs/tree/9e7718383f0c2c5c2cc4649d885f20873dcaa8a2)。本表是一次合并的实际交付范围。保留原项目历史和 [MIT 授权](../LICENSE)。

“移植”表示取了特定提交的部分实现并适配当前版本；“实现”表示参考功能另行编写；“保留”表示原版已有。表内结果均为代码及本地验证，不代表服务器已更新。

| 编号 | 功能 | 结果 | 使用入口、验收口径及限制 |
|---:|---|---|---|
| 01 | Builder ID 模型查询 | 移植 | 按账号来源和已存 Profile 选择模型查询参数，兼容缺来源字段但有默认值的旧 IdC 导入。没有依据时不猜测类型。 |
| 02 | 余额、模型查询分离 | 适配 | 列表失败不修改余额。参考 [OpenCodex #5937](https://github.com/lidge-jun/opencodex/pull/5937)，`kiro` 域名下，来源明确且无专属 Profile 的 Builder ID 使用 `GetUsageLimits` JSON 请求，服务 Profile 不参与选区；404/405/415 可退回 REST。其他类型继续按原有 REST 规则查询。离线覆盖企业 Profile、API Key、仅含 CREDIT 的响应、明细缺失、零用量、超额及重试条件；实际账号额度待上线核对。 |
| 03 | 模型错误分类 | 移植 | Invalid profileArn 明确显示为模型查询问题，不误报余额失败。 |
| 04 | 账号分组 | 移植 | 手动添加保留原入口；JSON、KAM 平铺和嵌套格式、Social 与 IdC 登录可预选分组。未选时保留导入文件分组，重登不改组。 |
| 05 | 账号模型目录对比 | 部分适配 | 凭据管理 → 模型对比与 Key 预览。账号分页、搜索、最近两次成功目录增减；普通刷新失败保留上次结果并标记。历史随缓存失效或重启清除。指定账号弹窗可在浏览器手动贴入同账号的 CLI 模型 ID 比较；未实现 Fork 的自动双来源抓取或上游翻页。 |
| 06 | 按客户端 Key 预览 | 实现 | 仅按 Key 分组与缓存预览。有效覆盖、过期或刷新失败目录独有的模型、全局自定义别名分开展示；停用、冷却和未知目录不计入覆盖。实际 `/v1/models` 会按需刷新、失败时可能沿用旧缓存，同名别名优先。预览不验证 Key 额度与对话权限。 |
| 07 | 模型目录同步 | 保留并扩展 | 新增账号继续在后台预热。启动时只预热无需刷新即可使用的账号。按当前分组重新取并集；打开预览只读本地，显式选择账号时才查询上游。无额外后台批量轮询。 |
| 08 | 余额窗口模型列表 | 部分适配 | 账号卡片或列表 → 更多操作 → 查看余额与模型。余额查询与本地模型详情分开；显示目录 ID、名称、描述和已返回的输入/输出上限、费率和推理档位（见第 31 项）。无字段则省略。 |
| 09 | 单账号缓存率 | 保留并标注 | 凭据卡片与列表均显示；默认 24 小时，可切今天（服务端自然日）、7 天、30 天。展开看读写 Token；无样本显示 —，有样本零命中显示 0%。 |
| 10 | 全池加权缓存率 | 保留并标注 | 先合计再相除：读取 /（普通输入 + 写入 + 读取）；不计输出。网关估算，非上游账单。 |
| 11 | 账号池仪表盘 | 移植 | 每 5 秒读本地统计：总数、启用数、可用数、总余额、预估时长、今日消耗、RPM、调度模式。 |
| 12 | 账号消耗与请求拆分 | 移植 | 每账号今日调用与积分、最近 60 秒消耗、成功及失败 RPM；池级速度按 5 分钟平滑。 |
| 13 | 余额时效 | 移植 | 区分 5 分钟内新鲜、上次余额、未知；估算包含上次余额并提示，不将旧余额当作新查询。 |
| 14 | 日报与月报 | 修复 | 仪表概览 → 用量报表。按账号或客户端 Key，支持调用时的 Key 分组筛选。服务端自然日归档独立于滚动窗口；单次最多 31 天，可选择历史月份。未结束、缺失、解析异常、分组未知均有提示。未补造历史，不改成本账本。 |
| 15 | 402 额度耗尽 | 移植 | 兼容嵌套 error.code 和小写命名空间，普通计费错误不能直接判定为额度耗尽。 |
| 16 | 429 来源 | 实现 | 后台区分本地网关与上游限流，保留状态码和 Retry-After。 |
| 17 | 账号保护 | 保留并扩展 | 原版 RPM 限制、429 冷却、明确停用识别、额度告警保留。凭据管理新增站内提示，可一键筛选冷却或停用。 |
| 18 | 模型查询止损 | 实现 | 明确停用 403 立即停止，清理旧目录，开启识别时停用账号。普通 403、400 和 429 不判成停用。已停用、冷却中及排队期间被暂停的账号不再发出新目录查询。 |
| 19 | 减少重复查询 | 保留并扩展 | 原版全局已关闭重新聚焦刷新；两个模型查询额外关闭断网重连刷新。手动刷新仍可用。 |
| 20 | 响应头、流静默超时 | 修复 | 配置文件 upstreamReadTimeoutSecs 管理响应头；upstreamStreamIdleTimeoutSecs 为正文读取静默上限，示例 600 秒。省略或 0 跟随原值；受连接及总时限共同约束。变更需重启。修复 MCP 响应头超时跳过尝试记录和重试的问题。 |
| 21 | 图片压缩结果缓存 | 修复 | 仅缓存成功缩图，按内容和处理参数区分。改为字节预算 LRU，120 秒失效。命中不延长寿命，相同键不重复入队。配置见第 35 项。 |
| 22 | 配置原子保存 | 移植 | 配置、客户端 Key、分组、代理池和余额缓存使用同目录临时文件替换；Unix 保留已有权限，新建默认 0600。 |
| 23 | 损坏状态文件备份 | 移植 | 客户端 Key、分组和代理池 JSON 损坏先隔离原件再初始化；权限或 I/O 错误不覆盖原件。主配置解析失败仍停止启动。 |
| 24 | 独立更新源 | 本机验证 | Compose 默认源码构建。认证下载按 Heykode/New-kiro 的发布标签定位文件 ID，经 GitHub API 获取归档和 SHA256SUMS；暂存与应用前校验。真实私有发布及容器重启未验证，暂保持自动更新关闭。 |
| 25 | 导入预览 | 实现 | 普通 JSON / KAM 两个入口共用粘贴、多文件、拖放和逐条预览。兼容平铺、嵌套及 `accounts` 数组。展示文件、原始序号、无效项、异常状态、本批和库内重复。只提交有效项。 |
| 26 | 回执与停止 | 修复 | 区分直接导入、余额验活、未创建、已清理和清理未确认。保留账号编号，兼容旧版未发送 `rolledBack: false` 的失败。验收事件索引、唯一性、汇总和计数。断流/取消提示核对，禁止自动重发。 |
| 27 | 验活隔离与持久化 | 实现 | 验活先保存为 `PendingVerification`，通过后才参与调度。失败删除，写盘失败保留禁用。断开后停止启动新项，已开始的验证收尾。重启仍待验证的条目应先核对，再移除或重新导入。直接导入仍走原有认证检查，不做余额验活。 |
| 28 | 单条添加、登录和重登 | 移植及适配 | 保存与余额查询分开反馈。Portal 支持组织邮箱；重登回填地区与入口，保留分组。能取得邮箱或 Profile 对照时拒绝明显不匹配；不透明凭据没有额外身份保证。余额通过不代表目录或对话通过。 |
| 29 | 批次来源、标签、优先级 | 移植及适配 | 来源和 `metadata.tags` 留空保留原值，标签可以搜索、不参与调度。批量编辑按所选账号设置优先级，优先顺序由现有调度设置决定。 |
| 30 | 余额与首次观测 | 实现 | 同一账号共用查询，卡片显示上次结果和刷新失败，弹窗标注采集时间。只为新增账号记录首次成功查到的剩余、限额、时间和当时保留窗口内的本地 Credit。无记录用 —，不补造旧额度。 |
| 31 | 模型详情与别名 | 移植及适配 | 按返回值展示倍率、单位和推理档位，合并目录取最大倍率，非实际扣费。自定义模型页可预览 JSON，按展示 ID 忽略大小写去重，只追加草稿，应用才保存。 |
| 32 | 统计 | 实现 | 卡片、缓存汇总和概览增加今天；Credit 对齐所选时间。Key 列表一次读取今日和近 30 个自然日的日志小计，另列累计计数和全局有日志天数。缺失天不补数。估算命中率及原计量时序保持不变。 |
| 33 | 单账号并发控制 | 移植 | 设置 → 调度 → 单账号并发。全局默认关闭，单账号可继承、单设或不限。与 RPM 独立，长流在途占用随结束或取消释放。本地繁忙单独标注。 |
| 34 | 客户端 Key 与池统计 | 移植及适配 | Key 写锁内序列化，锁外按版本串行原子写盘。池轮询仅取 ID、停用、冷却；单账号查余额仅读取该账号的超额周期。启动跳过需要刷新令牌的预热，不改变主动查询范围。 |
| 35 | 图片内存和重复处理 | 移植及适配 | `KIRO_RS_IMAGE_CACHE_MAX_BYTES` 默认为 67108864，设 0 关闭，首次使用读取。只存成功缩图；较大图片的 Token 估算另存最多 512 条摘要和数值。分块校验完整输入，长 JPEG 头回退。预算不等于进程内存上限。 |
| 36 | 请求阶段耗时 | 实现 | 日志详情显示请求转换、序列化、Token 估算、缓存计量、调度与凭据准备、请求构造、响应头及流式首个可发送内容。SQLite 兼容旧记录。不是客户端实际接收时刻。 |
| 37 | 展示和操作 | 实现 | 导入每页 30 条、批量合并回执。关闭返回菜单焦点。空列表有三种添加入口，分组与来源前置、长备注展开、编辑框滚动，隐私模式隐藏备注和分组。 |

## 2026-12-17 复查（相对 `6cd0b9b`）

- 登录与状态：网页重登校验失败不再先停用原账号。管理员停用、重置、更新与重登共用写盘顺序，写入失败保留内存和文件原值。手动重新导入仍分步执行；中断后需要核对启用状态。回归：`failed_portal_relogin_preserves_original_account`、`relogin_write_error_preserves_memory_and_file`。
- 调度：均衡模式按同一份在途计数比较负载，避免释放请求时最小值与筛选结果不一致。会话绑定在同一把锁内检查可用性并占位。回归：`sticky_selection_reserves_one_slot_and_releases_on_drop`。
- 导入与展示：嵌套停用标记参与跳过判断，移除后可重选同一文件。逐条回执齐全但汇总缺失或异常时显示“汇总待核对”。隐私模式遮挡粘贴内容。保存自定义模型后直接使用服务端返回的配置回填草稿。
- 余额与统计：余额和采集时间来自同一份数据，列表清空余额后不再显示旧查询值。概览预设使用服务端 `range` 参数，按现有小时或天粒度汇总；自定义日期仍使用 `startDate`、`endDate`。
- 上游核对：正式版仍为 [v0.9.11](https://github.com/ZyphrZero/kiro.rs/releases/tag/v0.9.11)，[master `01856e13`](https://github.com/ZyphrZero/kiro.rs/commit/01856e138bdee57bb0b724f571a565c3163407d9) 与上次核对相同，较正式版多 11 笔提交（含合并）。已部分移植 #190 和 #194；[#192](https://github.com/ZyphrZero/kiro.rs/pull/192) 将纯工具调用等没有正文的历史助手消息占位从空格改为空字符串，本次未合并。

## 流式思考签名（2026-12-18，相对 `9441847`）

| 依据 | New kiro 的适配范围 |
|---|---|
| 2ue/kiro.rs [流式分支](https://github.com/2ue/kiro.rs/blob/90e6f5b0571fa2714a332275be8dbe71120d833c/src/anthropic/stream.rs#L4553-L4575)、[换签测试](https://github.com/2ue/kiro.rs/blob/90e6f5b0571fa2714a332275be8dbe71120d833c/src/anthropic/stream.rs#L6978-L7014)、[非流式分支](https://github.com/2ue/kiro.rs/blob/90e6f5b0571fa2714a332275be8dbe71120d833c/src/anthropic/handlers.rs#L16108-L16124) | 采纳默认关闭、仅普通 Messages 流式可替换已有原签名、非流式优先保留原签名的策略。使用自有 `new-kiro:gateway:` 标识。未照搬签名布局或提前发出思考块的时机；[原提交](https://github.com/2ue/kiro.rs/commit/9c6db7bf1327106b1f89ae4e153f484ffc5272c8)同时更改多项行为，不能单独推算换签对评分的影响。 |
| [2ue 历史过滤](https://github.com/2ue/kiro.rs/blob/90e6f5b0571fa2714a332275be8dbe71120d833c/src/anthropic/converter/history.rs#L375-L384)、[pleaseai/shunt 回传隔离](https://github.com/pleaseai/shunt/commit/dedb858919222e887fab5125a655add2cc7da9fa) | 2ue 排除自产签名。这里另参考 shunt 封装、核验来源后恢复的做法，用进程内临时密钥认证加密原签名。模拟上游验证两个入口的工具续轮、分片拼接、隐藏正文、改动内容、切换路由和 Key 隔离。见 `src/anthropic/gateway_tests/signature_tests.rs` 及 `src/anthropic/signature.rs`。 |

## 本轮依据和验证（相对 `9601f7d`）

- 取用上游 ZyphrZero `01856e13`（组织登录和模型字段）、`9b56eba4`、`4390d575`（图片）；zc-zhangchen `b97d07ce`、`cef3eb32`（并发）、`1240b5f3`、`2e6220e3`（仅 Key 持久化）；claywong `d2126f2a`（优先级）。
- 参考 2ue `a2652536`、`a8d7f0dd`，TsinHzl `372ac09e`、`39bdb9be`、`064c1b90`、`24b934da`、`4404ba28`，mems-code `dd87e5e4`，claywong `12d50de4`，ykn1002 `00ff9cbc`、`32de9c59`，NevinXuHui `50a9432b`，zhouyu123666 `09dcd2f5`、`6d133089`、`0896361e`。接口不同时按本仓库字段、存储和错误处理实现。
- `admin-ui/scripts/check-account-cache-dashboard.cjs`：生产构建、Chrome、合成数据，所有 API 拦截。设置 `BENCH_IMPORT=1` 交替运行五次。100 条中位数 158 → 162 ms，500 条 1084 → 164 ms；结果区弹窗后代元素 932 / 4532 → 108 / 108。计时从填完 JSON 后点击前到完成标题，包括等待预览，不含真实上游。
- `verification_quarantine_survives_restart_and_io_errors` 注入写盘失败并重载文件；`disconnect_drains_started_verifications_without_scheduling_more` 以受控延迟模拟断连；`readers_progress_during_blocked_save_and_newest_snapshot_survives_restart` 阻塞文件写入并发结算 12 次；`key_windows_use_calendar_days_and_preserve_missing_data` 核对第 29/30 天与零值；`gateway_first_token_trace_ignores_metadata` 分开测试响应头和延迟正文。
- `pool_polling_preserves_status_without_computing_credentials` 比较合成账号的完整快照与轻量快照，停用、冷却、ID 一致。本机测试构建一次采样：100 条约 714 → 3 µs，1000 条约 8423 → 21 µs；仅计内存快照，未计网络、统计查询和锁竞争。
- 本地测试不能代替真实组织登录、真实余额、上游模型权限或 16 核服务器压力测试。没有依据调整计量顺序、伪造缓存命中率或宣称生产首字延迟改善。

## 来源与取舍

| 仓库 | 原始提交 | 合并方式 |
|---|---|---|
| Lyozc/kiro-rs-lyozc | [bca40074](https://github.com/Lyozc/kiro-rs-lyozc/commit/bca400746844dfe65c7a3e5bf8e3c89c0e6f269c) · [27bf4d76](https://github.com/Lyozc/kiro-rs-lyozc/commit/27bf4d76577fac6d59da58a1d5ddf4993da1e01d) | 移植模型逻辑、报错和分组控件；不强制改动余额域名。 |
| mems-code/kiro.rs | [1a388ab2](https://github.com/mems-code/kiro.rs/commit/1a388ab296976d2163dab8957ab50fae1f9c600a) · [1713591a](https://github.com/mems-code/kiro.rs/commit/1713591ab2894120e5a2526c0ca52076e273c963) | 参考旧格式兼容和归档报表，保留原有用量记录，单独聚合服务端自然日。 |
| claywong/kiro.rs | [de522d1c](https://github.com/claywong/kiro.rs/commit/de522d1cc32e837f24886f1f73ca03845193224b) | 移植 402 识别和回归测试。 |
| zc-zhangchen/kiro.rs | [e5a7c4b5](https://github.com/zc-zhangchen/kiro.rs/commit/e5a7c4b59a044d44f873611d4ba4ae19f7f7dc34) · [5ee5317b](https://github.com/zc-zhangchen/kiro.rs/commit/5ee5317bbbcf75a4b62f97674f14b95104508bd7) · [69870df3](https://github.com/zc-zhangchen/kiro.rs/commit/69870df3437f6d241783efcefe542ab919fd1116) · [bccd3cb8](https://github.com/zc-zhangchen/kiro.rs/commit/bccd3cb81bef08373530a49cf87369ec7b6fc69a) | 移植仪表盘及文件处理；429 基于现有 is_local 适配。 |
| 2ue/kiro.rs | [6f1efbac](https://github.com/2ue/kiro.rs/commit/6f1efbac559a4299349d7e9064757ada0e94a76b) · [e28536e5](https://github.com/2ue/kiro.rs/commit/e28536e520437e10475e45721d603464a4c6e359) · [52f354b8](https://github.com/2ue/kiro.rs/commit/52f354b85e5d04de6044deebda847a6986ce17c7) | 参考不同身份回归矩阵与目录对比设计。 |
| TsinHzl/kiro2cc-proxy | [f04f43c1](https://github.com/TsinHzl/kiro2cc-proxy/commit/f04f43c12391a49174fe77f9d1f05e940619368f) · [c4cc719e](https://github.com/TsinHzl/kiro2cc-proxy/commit/c4cc719e2878f4d589caff21b6888c0599f04565) | 参考 Key 模型预览与余额弹窗。 |
| NevinXuHui/kirors-0918 | [a4c56fc3](https://github.com/NevinXuHui/kirors-0918/commit/a4c56fc316c0f99c449ababa2ceb00bffa59f137) | 参考按接口隔离的测试思路。 |
| zhouyu123666/kiro.rs-admin | [4ff7a853](https://github.com/zhouyu123666/kiro.rs-admin/commit/4ff7a85394a4d4aa2555a6779c29cb0c74c87a68) | 参考静默超时与响应头时限的分离。 |
| ykn1002/kiro.rs | [ef421f8e](https://github.com/ykn1002/kiro.rs/commit/ef421f8e7e4d1aedf922dbb3e7b65a8ed6bcda8c) | 参考图片压缩结果复用。 |

## 复核与回归（相对 `d54fa4db`）

| 场景 | 原有问题和本次验收结果 | 复现入口 |
|---|---|---|
| 指定账号与账号池 | 原来点账号 A 可能由 B 实际执行。单账号改用 `POST /api/admin/credentials/{id}/models/test`，只试一次，失败不切换。保留 `/api/admin/models/test` 的池调度。模拟限流、停用、账号不存在、503、返回错误账号均未误报成功。 | `diagnostic_is_bound_to_one_account_and_respects_limits`、Chrome 模拟脚本 |
| 目录和余额 | 模拟成功后失败保留两次成功记录，明确停用后仍清除缓存。打开预览未发模型查询；账号 #101 余额显示 128,000 输入、4,096 输出，缺上限的条目未填值。 | `catalog_keeps_two_successful_observations_across_failure`、`operations.test.mjs`、Chrome 模拟脚本 |
| 11 月账期 | 原 31 日滚动窗口在第 47 天只能看到 14 Credit。模拟每日 1 Credit，重启、重复清理后，独立报表保留 30 次、30 Credit；同一账号换组前后分别为 10、20 次。空文件不算已覆盖，损坏行不触发清理。 | `src/admin/usage_daily.rs` 的两组测试 |
| 慢响应 | 响应头限制 1 秒，正文独立限制 3 秒，延迟 1.5 秒。MCP 恢复两次请求、一次失败记录、最终成功；流式正文在默认限制下中断，在独立限制下读完；普通慢响应头仍超时。 | `header_deadline_preserves_mcp_retry_and_stream_body_deadline` |
| 图片缓存 | 重复命中后优先保留该项，重复写入不挤走其它条目；验证过期、超限、未缩图处理。未推算生产 CPU 降幅。 | `image_resize::cache::tests`、`image_resize::tests` |
| 私有更新 | 隔离回环服务模拟按标签获取文件、跨地址跳转、直接返回校验文件；错误摘要或暂存文件损坏均无法安装。临时文件从旧内容替换为新内容，再恢复旧内容；未执行下载文件。 | `private_release_validates_redirect_checksum_staging_and_rollback_offline` |

用量报表读取缓存目录下的 `usage_log.YYYY-MM-DD.jsonl` 和 `usage_daily/YYYY-MM-DD.json`。后者只保存按账号编号、Key 编号和调用时分组聚合的计数及文件元数据，独立于原始日志保留期，当前不自动过期。每天整份替换，清理前重新汇总并回读核对；遇到异常保留原文件。原始日志缺少 `routingGroup` 表示分组未知，空字符串表示未绑定；筛选具体分组时不计入未知记录。只统计已记录的调用，不等于上游账单。已删除且没有归档的历史无法恢复。

## 复查后的本地验证

- Rust：`cargo test --locked --offline --quiet` 通过 1,376 项，0 失败，4 项按项目设置忽略；`cargo check --locked --offline --no-default-features` 通过。
- 管理端：在 `admin-ui` 执行 `npm run build`、`node --test src/lib/*.test.mjs`、`node scripts/check-account-cache-dashboard.cjs`（需 Playwright 与 Chromium，本次使用 Chrome）。15 项单测、23 项浏览器模拟检查通过，包括 320 / 390 像素、ID 不一致、刷新失败、清空旧余额、分组筛选、预设与自定义日期切换、日月报切换与历史缺口，页面错误和意外请求均为 0。
- 未发布 Release 或镜像，未部署。以上测试未使用真实 Kiro 账号、New API 内网链路、生产账本或私有发布包；无法据此判断线上账号状态、实际费率或容器重启结果。
