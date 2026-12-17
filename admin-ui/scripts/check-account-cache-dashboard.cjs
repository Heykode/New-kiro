// Run after the normal production build. Requires Playwright + Chromium.
// Serves dist locally and intercepts every API request; never contacts a backend.
const assert = require('node:assert/strict')
const fs = require('node:fs/promises')
const path = require('node:path')
const http = require('node:http')
const { chromium } = require('playwright')

const dist = path.resolve(__dirname, '../dist')
const output = process.env.CACHE_REVIEW_OUTPUT
  ? path.resolve(process.env.CACHE_REVIEW_OUTPUT)
  : path.resolve(__dirname, '../../target/account-cache-review')
const checks = []
const pageErrors = []
const unexpectedRequests = []
const credentials = [101, 102, 103].map(id => ({
  id, email: `review.${id}@example.test`, priority: 0, loadFactor: 10,
  disabled: false, failureCount: 0, totalFailureCount: 0, isCurrent: false,
  expiresAt: null, authMethod: 'social', hasProfileArn: true,
  profileArn: 'arn:aws:codewhisperer:us-east-1:000000000000:profile/review',
  successCount: 10, lastUsedAt: null, hasProxy: false, refreshFailureCount: 0,
  endpoint: 'ide', groups: [], metadata: {}, subscriptionTitle: 'KIRO PRO',
  balance: { id, subscriptionTitle: 'KIRO PRO', currentUsage: 0, usageLimit: 500,
    remaining: 500, usagePercentage: 0, nextResetAt: null, overageEnabled: false,
    overageCapable: false },
}))
const rows = [
  { credentialId: 101, email: credentials[0].email, calls: 56, errors: 2,
    inputTokens: 24000, outputTokens: 8600, cacheCreationTokens: 6000, cacheReadTokens: 70000 },
  { credentialId: 102, email: credentials[1].email, calls: 12, errors: 0,
    inputTokens: 40000, outputTokens: 2400, cacheCreationTokens: 10000, cacheReadTokens: 0 },
]

async function main() {
  await fs.mkdir(output, { recursive: true })
  const server = http.createServer(async (req, res) => {
    try {
      const url = new URL(req.url, 'http://localhost')
      const relative = url.pathname.replace(/^\/admin\//, '')
      const file = path.resolve(dist, relative || 'index.html')
      if (!file.startsWith(dist + path.sep)) { res.writeHead(404).end(); return }
      const mime = { '.html': 'text/html', '.js': 'text/javascript', '.css': 'text/css', '.svg': 'image/svg+xml' }
      res.setHeader('Content-Type', mime[path.extname(file)] || 'application/octet-stream')
      res.end(await fs.readFile(file))
    } catch { res.writeHead(404).end() }
  })
  await new Promise(resolve => server.listen(0, '127.0.0.1', resolve))
  const origin = `http://127.0.0.1:${server.address().port}`
  let browser
  try {
    browser = await chromium.launch({ headless: true, channel: process.env.PLAYWRIGHT_CHANNEL })
    async function scenario(options = {}) {
      const state = { mode: 'ok', rangeDelay: null, noCredentials: false, cacheRequests: [], modelTests: [], modelQueries: 0, ...options }
      const context = await browser.newContext({ viewport: { width: 1440, height: 1100 } })
      await context.addInitScript(mode => {
        localStorage.setItem('adminApiKey', 'synthetic-review-key')
        localStorage.setItem('adminTheme', JSON.stringify({ palette: 'graphite', mode }))
      }, options.theme || 'dark')
      await context.route('**/*', async route => {
        const request = route.request()
        const url = new URL(request.url())
        if (url.origin === 'https://fonts.googleapis.com' && url.pathname === '/css2') {
          return route.fulfill({ contentType: 'text/css', body: '/* offline browser test */' })
        }
        if (url.origin !== origin) {
          unexpectedRequests.push(request.url()); return route.abort()
        }
        if (!url.pathname.startsWith('/api/')) return route.continue()
        const send = (json, status = 200) => route.fulfill({ status, json })
        if (request.method() === 'POST' && url.pathname === '/api/admin/credentials/101/models/test') {
          state.modelTests.push(request.postDataJSON())
          return send({credentialId: state.modelTests.length === 1 ? 102 : 101, modelId: 'model-one', responseText: 'OK', latencyMs: 7})
        }
        if (request.method() === 'POST' && url.pathname === '/api/admin/credentials/batch-import') {
          const batch = request.postDataJSON()
          const n = batch.credentials.length
          state.requests = (state.requests || 0) + 1
          state.batch = batch
          if (state.mode === 'network') return route.abort()
          if (state.wait) await state.wait
          const fail = state.mode === 'mixed'
          const events = fail ? [
            {status:'failed', index:2, credentialId:205, rolledBack:true},
            {status:'failed', index:0},
            {status:'failed', index:1, credentialId:204}, // 旧后端不发送 false
          ] : Array.from({length: state.mode === 'cut' ? 1 : n}, (_, i) => ({status:'imported', credentialId:i+300, index:i}))
          if (state.mode === 'duplicate') events.push(events[0])
          if (state.mode === 'invalid') events.push({status:'failed', index:n})
          if (!['cut', 'missing-summary'].includes(state.mode)) events.push({status:'summary', summary:{total:n, verified:0, duplicate:0,
            imported:fail ? 0 : n, failed:fail ? 3 : 0, rolledBack:fail ? 1 : 0}})
          return route.fulfill({contentType:'text/event-stream', body:events.map(e => `data: ${JSON.stringify(e)}\r\n\r\n`).join('')})
        }
        if (request.method() !== 'GET') {
          unexpectedRequests.push(`${request.method()} ${url.pathname}`); return route.abort()
        }
        switch (url.pathname) {
          case '/api/admin/proxy-pool': return send({proxies: []})
          case '/api/admin/credentials/101/balance':
            if (state.balanceRemoved) return send({error: {message:'模拟余额失败'}}, 503)
            return send({...credentials[0].balance, currentUsage: 175, remaining: 325, usagePercentage: 35, observedAt: Math.floor(Date.now()/1000)})
          case '/api/admin/credentials/101/models':
            state.modelQueries++
            if (state.modelQueries > 1) return send({error: {message:'模拟查询失败'}}, 503)
            return send({id: 101, selectionMode: 'specified', models: [{modelId: 'model-one'}]})
          case '/api/admin/config/custom-models':
            return send({models: [{id:'local-alias',backendId:'model-one'}]})
          case '/api/admin/stats/period-report': {
            if (state.reportError) return send({error: 'offline'}, 503)
            const key = url.searchParams.get('by') === 'key'
            const date = url.searchParams.get('startDate')
            const monthly = date !== url.searchParams.get('endDate')
            return send({rows: [{...rows[0], id: key ? 12 : 101, credits: key && monthly ? 5.75 : 3.25}],
              coveredDays: [date], missingDays: monthly ? [date.slice(0,8)+'02'] : [],
              asOf: '2099-01-01', unknownGroupCalls: monthly ? 2 : 0, invalidRecords: monthly ? 1 : 0})
          }
          case '/api/admin/credentials': {
            const search = url.searchParams.get('search') || ''
            const status = url.searchParams.get('status')
            const filtered = state.noCredentials ? [] : state.legacyPagination ? credentials : credentials.filter(c =>
              c.email.includes(search) && (!status || status === 'healthy'))
            return send({ total: state.noCredentials ? 0 : 3, filteredTotal: state.legacyPagination ? undefined : filtered.length,
              available: state.noCredentials ? 0 : 3, currentId: 0, page: 1, pageSize: 12,
              stateCounts: { healthy: state.noCredentials ? 0 : 3, throttled: 0, quota: 0, dead: 0, suspended: 0, total: state.noCredentials ? 0 : 3 },
              metadataSchema: { type: 'object', properties: {}, additionalProperties: true },
              credentials: filtered.map(c => state.balanceRemoved && c.id === 101 ? {...c, balance:undefined} : c) })
          }
          case '/api/admin/stats/overview': return send({ activeCredentials: 3, activeClientKeys: 1 })
          case '/api/admin/stats/timeseries':
            state.seriesParams = Object.fromEntries(url.searchParams)
            return send([])
          case '/api/admin/stats/by-model': return send([])
          case '/api/admin/stats/by-key': return send([{...rows[0], keyId: 12, name: 'Test', credits: 5.75}])
          case '/api/admin/stats/by-credential': {
            if (url.searchParams.has('startDate')) return send([{...rows[0], credits: 3.25}])
            state.cacheRequests.push(url.search)
            if (state.rangeDelay) await state.rangeDelay
            if (state.mode === 'error') return send({ error: 'synthetic outage' }, 503)
            if (state.mode === 'missing') return send(rows.map(({ cacheCreationTokens, cacheReadTokens, ...row }) => row))
            if (state.mode === 'empty') return send([])
            if (state.mode === 'boundary') return send([
              { ...rows[0], inputTokens: 9996, cacheCreationTokens: 0, cacheReadTokens: 4 },
              { ...rows[1], inputTokens: 4, cacheCreationTokens: 0, cacheReadTokens: 9996 },
            ])
            return send(rows.map(row => ({ ...row, cacheReadTokens: url.searchParams.get('range') === '7d' ? 50000 : row.cacheReadTokens })))
          }
          case '/api/admin/config/load-balancing': return send({ mode: 'balanced' })
          case '/api/admin/config/account-throttle': return send({ failover: true, cooldownSecs: 60 })
          case '/api/admin/config/self-heal': return send({ enabled: false, rules: [] })
          case '/api/admin/system/update/check': return send({ currentVersion: '0.9.7', latestVersion: '0.9.7', hasUpdate: false })
          case '/api/admin/traces/failure-stats': return send({})
          case '/api/admin/stats/credential-pool-metrics': return send({
            totalCredentials: 3, enabledCredentials: 3, availableCredentials: 3, remainingCredits: 1500,
            balanceFreshCount: 3, balanceStaleCount: 0, balanceUnknownCount: 0, estimatedRemainingHours: null,
            burnRateCreditsPerMin: 0, todayConsumedCredits: 2.5, enabledRecent1mCredits: 0,
            availableRpm: 3, availableRpmSuccess: 2, availableRpmErrors: 1, loadBalancingMode: 'balanced', invertPriority: false,
          })
          case '/api/admin/stats/model-catalog':
            if (url.searchParams.get('credentialId') === '101') return send([{
              id:101, models:['model-one','name-only'], details:[
                {modelId:'model-one', modelName:'Model One', maxInputTokens:128000, maxOutputTokens:4096, rateMultiplier:1.5, rateUnit:'Credit', supportedEfforts:['high','low']},
                {modelId:'name-only'}
              ]
            }])
            return send([
            { id: 101, groups: ['A'], disabled: false, cooling: false, ageSecs: 2, stale: false, models: ['model-one'], previousIds: ['model-old'] },
            { id: 102, groups: ['B'], disabled: false, cooling: false, ageSecs: 2, stale: false, models: ['model-two'] },
            ...Array.from({length: 9}, (_, i) => ({id: i+103, groups:['B'], disabled:true, ageSecs:null, models:null})),
          ])
          case '/api/admin/client-keys': return send({ total: 1, keys: [{ id: 12, name: 'Test', group: 'A', disabled: false }] })
          case '/api/admin/stats/credential-activity': return send({})
          case '/api/admin/groups': return send({ total: 0, groups: [] })
          default:
            unexpectedRequests.push(url.pathname)
            return send({ error: 'unmocked endpoint' }, 404)
        }
      })
      const page = await context.newPage()
      page.on('pageerror', error => pageErrors.push(error.message))
      await page.goto(`${origin}/admin/#/credentials`)
      await page.getByPlaceholder('搜索来源渠道 / 备注 / 邮箱').waitFor()
      const summary = page.getByRole('region', { name: '账号缓存统计', exact: true })
      return { page, context, state, summary }
    }

    const samples = {100: [], 500: []}
    const sizes = [1, ...Array.from({length: process.env.BENCH_IMPORT ? 5 : 1}, () => [100,500]).flat()]
    for (const mode of ['mixed', 'cut', 'duplicate', 'invalid', 'missing-summary', 'network', 'stopped', 'kam', ...sizes]) {
      const { page, context, state } = await scenario({ mode })
      page.setDefaultTimeout(8000)
      const trigger = page.getByRole('button', { name: '登录 / 导入 / 导出' })
      await trigger.click()
      await page.getByRole('menuitem', {name:mode === 'kam' ? 'Kiro Account Manager 导入' : '批量导入', exact:true}).click()
      const dlg = page.getByRole('dialog')
      const n = typeof mode === 'number' ? mode : 3
      let release
      if (mode === 'stopped') state.wait = new Promise(resolve => {release = resolve})
      if (mode === 'kam') {
        const rows = [{ credentials:{refreshToken:'synthetic-a'} }, {}, {refreshToken:'synthetic-a'}, {refreshToken:'synthetic-b',status:'error'}, {credentials:{refreshToken:'synthetic-c',disabled:true}}]
        const file = (name, text) => ({name, mimeType:'application/json', buffer:Buffer.from(text)})
        const picker = dlg.locator('input[type=file]')
        const files = [file('test.json', JSON.stringify({accounts:rows})), file('bad.json', '{')]
        await picker.setInputFiles(files)
        await dlg.getByRole('button', {name:'移除 2 个文件'}).click()
        assert.equal(await picker.evaluate(el => el.files.length), 0)
        await picker.setInputFiles(files)
        await dlg.getByText('共 6 条 · 可导入 1 · 无效 2 · 重复 1 · 跳过 2').waitFor()
        assert.match(await dlg.innerText(), /test.json #2/)
        assert.match(await dlg.innerText(), /与本批第 1 条重复/)
        await dlg.getByPlaceholder(/批次来源/).fill('synthetic')
        await dlg.getByPlaceholder(/标签/).fill('local')
      } else {
        await dlg.locator('textarea').fill(JSON.stringify(Array.from({length:n}, (_,i) => ({kiroApiKey:`synthetic-${i}`}))))
      }
      const start = await page.evaluate(() => performance.now())
      await dlg.getByRole('button', {name:mode === 'mixed' ? '开始导入并验活' : '直接导入（不验活）',exact:true}).click()
      if (mode === 'stopped') {
        await dlg.getByRole('button',{name:'停止导入'}).click()
        release()
      }
      const heading = mode === 'mixed' ? '验活完成' : mode === 'stopped' ? '已停止，结果待核对' : typeof mode === 'number' || mode === 'kam' ? '导入完成' : '结果不完整'
      await dlg.getByText(heading,{exact:true}).waitFor()
      const ms = Math.round(await page.evaluate(() => performance.now()) - start)
      const text = await dlg.innerText()
      assert.equal(state.requests, 1)
      if (mode === 'mixed') {
        assert.match(text, /清理未确认 1 条/)
        assert.match(text, /清理未确认\s+账号 #204/)
        assert.match(text, /已清理\s+账号 #205/)
        assert.equal(text.match(/未创建/g).length, 1)
      }
      if (mode === 'cut') assert.match(text, /已确认 1，待核对 2/)
      if (['missing-summary', 'duplicate', 'invalid'].includes(mode)) {
        assert.doesNotMatch(text, /待核对 0/)
        assert.match(text, /已收到 3 条回执，汇总待核对/)
      }
      if (mode === 'kam') {
        assert.equal(state.batch.credentials.length, 1)
        assert.equal(state.batch.credentials[0].sourceChannel, 'synthetic')
        assert.equal(state.batch.credentials[0].metadata.tags, 'local')
      }
      if (n >= 100) {
        const nodes = await dlg.locator('*').count()
        samples[n].push({ms,nodes})
        assert.equal(state.batch.credentials.length, n)
        assert.equal(await dlg.locator('li').count(),30)
        await dlg.getByRole('button',{name:'下一页'}).click()
        await dlg.getByText(/账号 #330/).waitFor()
      }
      await dlg.getByRole('button',{name:'关闭', exact:true}).first().click()
      await page.waitForFunction(() => document.activeElement?.textContent.includes('登录 / 导入 / 导出'))
      await context.close()
    }
    console.log('Import benchmark', JSON.stringify(samples))
    checks.push('batch preview, out-of-order cleanup, interrupted/invalid/duplicate streams, cancellation, paging and focus')

    const { page, context, state, summary } = await scenario()
    const assertText = async (locator, expected) => {
      await locator.filter({ hasText: expected }).waitFor()
      assert.match((await locator.innerText()).replace(/\s+/g, ' '), expected)
    }
    await assertText(summary, /46\.7%/)
    assert.equal(await summary.count(), 1)
    assert.equal(state.cacheRequests.length, 1, 'all cards must share one cache query')
    await assertText(summary, /含 2 次失败/)
    await page.getByRole('button', { name: '模型对比与 Key 预览' }).click()
    const dialog = page.getByRole('dialog')
    await assertText(dialog, /model-two/)
    await dialog.getByRole('button', {name:'下一页'}).click()
    await assertText(dialog, /#111/)
    await dialog.getByLabel('客户端 Key').selectOption('12')
    await assertText(dialog, /匹配 1 个账号/)
    assert.doesNotMatch(await dialog.innerText(), /model-two/)
    await assertText(dialog, /local-alias → model-one/)
    await assertText(dialog, /不再列出 model-old/)
    assert.equal(state.modelQueries, 0)
    await page.screenshot({ path: path.join(output, 'model-preview.png') })
    await dialog.getByRole('button', { name: '查询', exact: true }).click()
    const testDialog = page.getByRole('dialog', {name:'凭据 #101 可用模型'})
    await testDialog.getByText('与同一账号的 CLI 模型列表对比').click()
    await testDialog.getByLabel('CLI 模型 ID').fill('model-one\nmodel-cli\nmodel-one')
    await assertText(testDialog, /共同列出 1 个/)
    await assertText(testDialog, /仅手动输入的 CLI 列出：model-cli/)
    assert.equal(state.modelQueries, 1)
    assert.equal(state.modelTests.length, 0)
    checks.push('manual CLI comparison deduplicates pasted IDs in the browser without sending model requests')
    const run = testDialog.getByRole('button', {name:'真实测试'})
    await run.click()
    await assertText(testDialog, /与测试目标不符/)
    assert.doesNotMatch(await testDialog.innerText(), /请求成功/)
    await run.click()
    await assertText(testDialog, /实际凭据 #101/)
    assert.deepEqual(state.modelTests, [{ modelId:'model-one' }, { modelId:'model-one' }])
    await testDialog.getByTitle('刷新模型列表').click()
    await assertText(testDialog, /上次成功/)
    assert.equal(await run.isDisabled(), true)
    await page.keyboard.press('Escape')
    await testDialog.waitFor({state:'hidden'})
    checks.push('single-account request rejects mismatched results; failed refresh cannot show a fresh success')
    await page.keyboard.press('Escape')
    await dialog.waitFor({ state: 'hidden' })
    checks.push('catalog only previews cached models for the selected Key group')
    const queriesBeforeBalance = state.modelQueries
    await page.getByRole('button', {name:'凭据 #101 更多操作', exact:true}).click()
    await page.getByRole('menuitem', {name:'查看余额与模型'}).click()
    const balanceDialog = page.getByRole('dialog', {name:'凭据 #101 余额信息'})
    await assertText(balanceDialog, /Model One/)
    await assertText(balanceDialog, /输入上限 128,000 Token/)
    await assertText(balanceDialog, /输出上限 4,096 Token/)
    await assertText(balanceDialog, /name-only/)
    await assertText(balanceDialog, /1.5× Credit/)
    await assertText(balanceDialog, /high \/ low/)
    assert.equal(await balanceDialog.getByText(/输入上限/).count(), 1)
    assert.equal(queriesBeforeBalance, state.modelQueries)
    await page.screenshot({path:path.join(output,'balance-models.png')})
    await page.keyboard.press('Escape')
    await balanceDialog.waitFor({state:'hidden'})
    await page.locator('[data-credential-id="101"]').filter({hasText:/35(?:\.0)?%/}).first().waitFor()
    checks.push('balance details show only the requested cached metadata without a model query or invented limits')
    const search = page.getByPlaceholder('搜索来源渠道 / 备注 / 邮箱')
    state.balanceRemoved = true
    await search.fill('review.101')
    const account = page.locator('[data-credential-id="101"]').first()
    await account.getByText('尚未获取余额数据').waitFor()
    await account.getByRole('button', {name:'查询余额', exact:true}).click()
    await account.getByText('余额查询失败，暂无可用数据').waitFor()
    assert.doesNotMatch(await account.innerText(), /35(?:\.0)?%/)
    state.balanceRemoved = false
    checks.push('a newer empty snapshot clears old balance and failed refresh shows no invented value')
    await search.fill('no-such-account')
    await page.getByRole('button', { name: '显示全部凭据', exact: true }).waitFor()
    await page.getByText('当前筛选条件下没有凭据', { exact: true }).waitFor()
    await assertText(summary, /46\.7%/)
    await summary.getByRole('button', { name: '展开明细' }).click()
    await assertText(summary, /review\.101@example\.test/)
    assert.equal(state.cacheRequests.length, 1, 'credential filters must not refetch cache stats')
    await page.screenshot({ path: path.join(output, 'dashboard-filter-empty.png'), fullPage: true })
    checks.push('server-paginated search with zero matches retains one complete summary')

    await search.fill('')
    await page.getByRole('button', { name: /0.*封禁/ }).click()
    await page.getByRole('button', { name: '显示全部凭据', exact: true }).waitFor()
    await assertText(summary, /46\.7%/)
    assert.equal(await summary.count(), 1)
    await page.getByRole('button', { name: '显示全部凭据', exact: true }).click()
    checks.push('empty suspended-status filter retains the summary')
    await page.locator('details summary').first().waitFor()
    const metrics = page.locator('details').filter({ has: page.locator('summary', { hasText: '缓存命中率' }) })
    assert.equal(await metrics.count(), 3)
    assert.match(await metrics.nth(0).locator('summary').innerText(), /70\.0%/)
    assert.match(await metrics.nth(1).locator('summary').innerText(), /0\.0%/)
    assert.match(await metrics.nth(2).locator('summary').innerText(), /—/)
    await metrics.first().locator('summary').focus()
    await page.keyboard.press('Enter')
    await metrics.first().getByText(/缺少上游用量的失败请求/).waitFor()
    checks.push('card zero/no-usage distinction and keyboard-accessible accounting explanation')

    state.mode = 'error'
    await summary.getByRole('button', { name: '刷新缓存统计' }).click()
    await summary.getByText('刷新失败，显示上次数据', { exact: true }).waitFor()
    await assertText(summary, /46\.7%/)
    await assertText(metrics.first().locator('summary'), /70\.0%.*上次数据/)
    await page.screenshot({ path: path.join(output, 'dashboard-refresh-failed.png'), fullPage: true })
    state.mode = 'ok'
    await summary.getByRole('button', { name: '刷新缓存统计' }).click()
    await summary.getByText('刷新失败，显示上次数据', { exact: true }).waitFor({ state: 'hidden' })
    checks.push('refresh failure retains numbers with stale notice; successful retry clears it')

    let releaseRange
    state.rangeDelay = new Promise(resolve => { releaseRange = resolve })
    await summary.getByRole('button', { name: '7天', exact: true }).click()
    await assertText(summary, /正在加载统计/)
    assert.equal(await summary.locator('strong').innerText(), '—')
    assert.match((await metrics.first().locator('summary').innerText()).replace(/\s+/g, ' '), /—.*近7天/)
    state.rangeDelay = null
    releaseRange()
    await assertText(summary, /55\.6%/)
    checks.push('new range clears prior range numbers during loading')

    await summary.getByRole('button', { name: '30天', exact: true }).click()
    await assertText(summary, /46\.7%/)
    assert.ok(state.cacheRequests.some(query => new URLSearchParams(query).get('range') === '30d' && new URLSearchParams(query).get('granularity') === 'day'))
    assert.ok(state.cacheRequests.every(query => !/[?&](group|keyId|search)=/.test(query)))
    checks.push('30-day range uses daily buckets; all cache queries are unfiltered')

    await summary.getByRole('button', { name: '今天', exact: true }).click()
    await assertText(summary, /46\.7%/)
    assert.ok(state.cacheRequests.some(query => new URLSearchParams(query).get('range') === 'today'))
    state.mode = 'missing'
    await summary.getByRole('button', { name: '刷新缓存统计' }).click()
    await assertText(summary, /缓存用量缺失或无效/)
    assert.equal(await summary.locator('strong').innerText(), '—')
    await assertText(metrics.first(), /缓存用量缺失或无效/)
    checks.push('old backend missing fields explains unavailable totals and card rates')

    state.mode = 'boundary'
    await summary.getByRole('button', { name: '刷新缓存统计' }).click()
    await assertText(metrics.nth(0).locator('summary'), /<0\.1%/)
    await assertText(metrics.nth(1).locator('summary'), />99\.9%/)
    checks.push('small/near-complete hits preserve nonzero/partial semantics')

    await page.getByRole('button', { name: '隐私防护', exact: true }).click()
    assert.equal((await summary.innerText()).includes('review.101@example.test'), false)
    assert.equal(await summary.locator('[title="review.101@example.test"]').count(), 0)
    await page.getByTitle('列表视图', { exact: true }).click()
    await assertText(metrics.nth(0).locator('summary'), /<0\.1%/)
    checks.push('privacy removes full email/title; list mode uses same metric')

    for (const width of [1440, 390, 320]) {
      await page.setViewportSize({ width, height: 1000 })
      const bounds = await summary.boundingBox()
      assert.ok(bounds.x >= 0 && bounds.x + bounds.width <= width, `summary fits ${width}px`)
      assert.equal(await summary.evaluate(el => el.scrollWidth > el.clientWidth), false)
      await page.screenshot({ path: path.join(output, `dashboard-${width}.png`), fullPage: true })
    }
    assert.equal(await summary.getByRole('group', { name: '缓存统计时间范围' }).count(), 1)
    const toggle = summary.getByRole('button', { name: '收起明细' })
    const panelId = await toggle.getAttribute('aria-controls')
    assert.ok(await page.evaluate(id => !!document.getElementById(id), panelId))
    await toggle.click()
    assert.equal(await summary.getByRole('button', { name: '展开明细' }).getAttribute('aria-controls'), null)
    checks.push('summary fits desktop/390/320 widths; disclosure references and range group valid')

    state.mode = 'empty'
    await summary.getByRole('button', { name: '刷新缓存统计' }).click()
    await assertText(summary, /所选时间内暂无调用/)
    assert.equal(await summary.locator('strong').innerText(), '—')
    checks.push('empty usage shows no-calls state')
    await context.close()

    const initialError = await scenario({ mode: 'error' })
    await assertText(initialError.summary, /加载失败，暂不显示统计/)
    assert.equal(await initialError.summary.locator('strong').innerText(), '—')
    await initialError.context.close()
    checks.push('initial failure does not fabricate zero usage')

    const legacy = await scenario({ legacyPagination: true, theme: 'light' })
    await assertText(legacy.summary, /46\.7%/)
    await legacy.page.getByPlaceholder('搜索来源渠道 / 备注 / 邮箱').fill('no-such-account')
    await legacy.page.getByRole('button', { name: '显示全部凭据', exact: true }).waitFor()
    await legacy.page.getByText('当前筛选条件下没有凭据', { exact: true }).waitFor()
    await assertText(legacy.summary, /46\.7%/)
    assert.equal(await legacy.page.locator('html').evaluate(el => el.classList.contains('dark')), false)
    await legacy.page.screenshot({ path: path.join(output, 'dashboard-light-legacy-filter.png'), fullPage: true })
    await legacy.context.close()
    checks.push('client-side filtering with legacy pagination also retains summary; light theme renders')

    const emptyPool = await scenario({ noCredentials: true })
    await emptyPool.page.getByText('暂无凭据', { exact: false }).first().waitFor()
    assert.equal(await emptyPool.summary.count(), 0)
    await emptyPool.context.close()
    checks.push('zero configured credentials hides summary')

    const report = await scenario()
    await report.page.goto(`${origin}/admin/#/overview`)
    await report.page.getByText('用量报表 · 日报 / 月报').click()
    assert.deepEqual(report.state.seriesParams, {range:'24h', granularity:'hour'})
    for (const [label, range] of [['今天','today'], ['7 天','7d'], ['30 天','30d']]) {
      const pending = report.page.waitForRequest(req => req.url().includes('/stats/timeseries?'))
      await report.page.getByRole('button', {name:label, exact:true}).click()
      assert.deepEqual(Object.fromEntries(new URL((await pending).url()).searchParams), {range, granularity:'hour'})
    }
    // 快速切回 24h 会复用首次请求的有效缓存，不能依赖下一次自动刷新。
    await report.page.getByRole('button', {name:'24 小时', exact:true}).click()
    await report.page.getByText('近 24 小时 · 按小时', {exact:true}).first().waitFor()
    const trendDates = report.page.locator('input[type=date]')
    await trendDates.last().fill('2026-10-02')
    await trendDates.nth(-2).fill('2026-10-01')
    const custom = report.page.waitForRequest(req => req.url().includes('/stats/timeseries?'))
    await report.page.getByRole('button', {name:'应用', exact:true}).click()
    assert.deepEqual(Object.fromEntries(new URL((await custom).url()).searchParams),
      {startDate:'2026-10-01', endDate:'2026-10-02', granularity:'hour'})
    checks.push('overview presets use server ranges instead of inclusive calendar dates')
    const panel = report.page.locator('details').filter({hasText: '用量报表'})
    await assertText(panel, /3\.2500 Credit/)
    await assertText(panel, /归档合计/)
    await panel.getByLabel('报表周期').selectOption('month')
    await panel.getByLabel('汇总维度').selectOption('key')
    await assertText(panel, /5\.7500 Credit/)
    await assertText(panel, /Test #12/)
    await assertText(panel, /已记录小计/)
    await assertText(panel, /2 次调用的分组未知/)
    await assertText(panel, /1 条记录无法解析/)
    await assertText(panel, /1 天没有日志或归档/)
    await report.page.screenshot({path: path.join(output, 'period-report.png'), fullPage: true})
    report.state.reportError = true
    await panel.getByRole('button', {name:'刷新', exact:true}).click()
    await assertText(panel, /报表加载失败/)
    assert.doesNotMatch(await panel.innerText(), /5\.7500 Credit/)
    checks.push('missing dates, malformed records and historical group gaps are explicit; failed reload clears totals')
    await report.context.close()
    checks.push('daily report by account and calendar month by Key use separate totals')
    assert.deepEqual(pageErrors, [])
    assert.deepEqual(unexpectedRequests, [])
    const result = { checks, pageErrors, unexpectedRequests }
    await fs.writeFile(path.join(output, 'result.json'), JSON.stringify(result, null, 2))
    console.log(JSON.stringify(result, null, 2))
  } finally {
    if (browser) await browser.close()
    await new Promise(resolve => server.close(resolve))
  }
}

main().catch(error => { console.error(error); process.exitCode = 1 })
