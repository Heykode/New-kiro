import { useEffect, useMemo, useRef, useState } from 'react'
import { useQuery, useQueryClient } from '@tanstack/react-query'
import { toast } from 'sonner'
import { AccountGroupField } from '@/components/account-group-field'
import { Dialog, DialogContent, DialogHeader, DialogTitle, DialogFooter } from '@/components/ui/dialog'
import { Button } from '@/components/ui/button'
import { Input } from '@/components/ui/input'
import { useCredentials } from '@/hooks/use-credentials'
import { batchImportCredentials, getProxyPool, type BatchImportItemEvent } from '@/api/credentials'
import { previewImport, type ImportFormat, type PreviewRow } from '@/lib/import-preview'

export interface BatchImportDialogProps {
  open: boolean
  onOpenChange: (open: boolean) => void
  initialFormat?: ImportFormat
  privacyMode?: boolean
  trigger?: React.RefObject<HTMLButtonElement | null>
}

const PAGE = 30
const labels = { ready: '可导入', skipped: '已跳过', duplicate: '重复', invalid: '无效' }
function describe(e: BatchImportItemEvent) {
  if (e.status === 'verified') return `余额验活通过${e.usage ? ` · ${e.usage}` : ''}`
  if (e.status === 'imported') return '已导入（未验活）'
  if (e.status === 'duplicate') return '服务端查重：已存在'
  const safe = ['凭据或配置无效', '上游请求失败', '余额数据无效', '请求受限', '账号已移除', '服务端处理失败']
  const reason = e.error && safe.includes(e.error) ? `${e.error} · ` : ''
  if (e.rolledBack) return `${reason}验活失败，已清理`
  if (e.credentialId != null) return `${reason}失败，清理未确认`
  return `${reason}失败，未创建`
}

export function BatchImportDialog(props: BatchImportDialogProps) {
  return props.open ? <ImportForm {...props} /> : null
}

function ImportForm({ onOpenChange, privacyMode, trigger, initialFormat = 'auto' }: BatchImportDialogProps) {
  const [format, setFormat] = useState(initialFormat)
  const [groups, setGroups] = useState<string[]>([])
  const [source, setSource] = useState('')
  const [tags, setTags] = useState('')
  const [skip, setSkip] = useState(true)
  const [input, setInput] = useState('')
  const [files, setFiles] = useState<File[]>([])
  const picker = useRef<HTMLInputElement>(null)
  const [rows, setRows] = useState<PreviewRow[]>([])
  const [phase, setPhase] = useState<'preview' | 'running' | 'done' | 'incomplete' | 'stopped'>('preview')
  const [verify, setVerify] = useState(false)
  const [page, setPage] = useState(0)
  const [concurrency, setConcurrency] = useState('8')
  const [preparing, setPreparing] = useState(false)
  const results = useRef(new Map<number, BatchImportItemEvent>())
  const [counts, setCounts] = useState({ received: 0, success: 0, failed: 0, duplicate: 0, cleanup: 0 })
  const abort = useRef<AbortController | null>(null)
  const { data: existing, isError } = useCredentials()
  const client = useQueryClient()
  const { data: pool } = useQuery({ queryKey: ['proxy-pool'], queryFn: getProxyPool })
  const preview = phase === 'preview'
  const running = phase === 'running'
  const hasInput = !!(input.trim() || files.length)
  useEffect(() => () => abort.current?.abort(), [])
  useEffect(() => { setPage(0) }, [files, format, input, skip])
  useEffect(() => {
    if (!preview) return
    setRows([])
    setPreparing(hasInput)
    if (!hasInput || !existing) return
    let active = true
    const timer = setTimeout(async () => {
      try {
        const sources = await Promise.all(files.map(async file => ({ name: file.name, text: await file.text().catch(() => undefined) })))
        if (input.trim()) sources.unshift({ name: '粘贴', text: input })
        const next = await previewImport(sources, format, skip, existing)
        if (active) {
          setRows(next)
          setPage(current => Math.min(current, Math.max(0, Math.ceil(next.length / PAGE) - 1)))
        }
      } catch { if (active) toast.error('无法生成预览，请检查文件和字段类型') }
      finally { if (active) setPreparing(false) }
    }, 80)
    return () => { active = false; clearTimeout(timer) }
  }, [existing, files, format, input, skip, preview, hasInput])

  const stats = useMemo(() => {
    const totals = { ready: 0, invalid: 0, skipped: 0, duplicate: 0 }
    for (const row of rows) totals[row.status]++
    return totals
  }, [rows])
  const start = async (check: boolean) => {
    if (!preview || abort.current || !stats.ready || preparing) return
    const proxies = pool?.proxies.filter(p => p.enabled) ?? []
    const selected = rows.flatMap((row, index) => row.request ? [{ index, request: row.request }] : [])
    const credentials = selected.map(({ request: r }) => ({
      ...r, groups: groups.length ? groups : r.groups, sourceChannel: source.trim() || r.sourceChannel,
      metadata: r.metadata && tags.trim() ? { ...r.metadata, tags: tags.trim() } : r.metadata,
      proxyUrl: r.proxyUrl ?? proxies[Math.floor(Math.random() * proxies.length)]?.url,
    }))
    const controller = new AbortController()
    abort.current = controller
    setVerify(check)
    setPhase('running')
    setPage(0)
    setRows(rows.map(row => ({ ...row, request: undefined })))
    setInput('')
    setFiles([])
    const totals = { ...counts }
    let timer: ReturnType<typeof setTimeout> | undefined
    const publish = () => { setCounts({ ...totals }); timer = undefined }
    try {
      await batchImportCredentials({ credentials, verify: check, concurrency: Number(concurrency) }, e => {
        results.current.set(selected[e.index].index, e)
        totals.received++
        if (e.status === 'failed') {
          totals.failed++
          if (!e.rolledBack && e.credentialId != null) totals.cleanup++
        } else if (e.status === 'duplicate') totals.duplicate++
        else totals.success++
        timer ??= setTimeout(publish, 75)
      }, () => setPhase('done'), controller.signal)
    } catch {
      setPhase(controller.signal.aborted ? 'stopped' : 'incomplete')
      toast.warning('导入结果不完整，请刷新账号列表核对，勿重复提交。')
    } finally {
      clearTimeout(timer)
      publish()
      abort.current = null
      void client.invalidateQueries({ queryKey: ['credentials'] })
    }
  }
  const validConcurrency = Number.isInteger(+concurrency) && +concurrency >= 1 && +concurrency <= 16
  const blocked = !stats.ready || preparing || !validConcurrency || isError
  const pages = Math.ceil(rows.length / PAGE)
  const summaryUnconfirmed = (phase === 'incomplete' || phase === 'stopped') && counts.received === stats.ready
  const title = running ? '导入中' : phase === 'done' ? (verify ? '验活完成' : '导入完成') : phase === 'stopped' ? '已停止，结果待核对' : '结果不完整'
  return <Dialog open onOpenChange={open => { if (!open && running) abort.current?.abort(); else onOpenChange(open) }}>
    <DialogContent onCloseAutoFocus={event => {
      if (trigger?.current) { event.preventDefault(); trigger.current.focus() }
    }} className="sm:max-w-2xl max-h-[90dvh] flex flex-col overflow-hidden">
      <DialogHeader><DialogTitle>{initialFormat === 'kam' ? 'Kiro Account Manager 导入' : '批量导入凭据'}</DialogTitle></DialogHeader>
      <div className="min-h-0 overflow-y-auto space-y-3 text-sm px-1">
        {preview && <>
          <div className="flex flex-wrap gap-2 items-center">
            <select aria-label="文件格式" className="rounded border bg-background p-2" value={format} onChange={e => setFormat(e.target.value as ImportFormat)}>
              <option value="auto">自动识别</option><option value="json">普通 JSON</option><option value="kam">KAM</option>
            </select>
            <label>并发（1–16） <input className="w-16 rounded border bg-background p-2" type="number" min="1" max="16" value={concurrency} onChange={e => setConcurrency(e.target.value)} /></label>
            <label><input type="checkbox" checked={skip} onChange={e => setSkip(e.target.checked)} /> 跳过异常或停用账号</label>
          </div>
          <div className="rounded-lg border border-dashed p-2 space-y-2" onDragOver={e => e.preventDefault()} onDrop={e => { e.preventDefault(); setFiles(Array.from(e.dataTransfer.files)) }}>
            <input ref={picker} aria-label="选择 JSON 文件" type="file" multiple accept=".json,application/json" hidden onChange={e => {
              setFiles(Array.from(e.target.files ?? []))
              e.target.value = ''
            }} />
            <Button size="sm" variant="outline" onClick={() => picker.current?.click()}>选择 JSON 文件</Button>
            {files.length > 0 && <Button size="sm" variant="ghost" onClick={() => setFiles([])}>移除 {files.length} 个文件</Button>}
            <textarea spellCheck={false} autoComplete="off" aria-label="JSON 格式凭据" className={`block w-full rounded-md bg-secondary/40 p-2 text-xs font-mono ${privacyMode ? 'text-transparent selection:text-transparent caret-foreground placeholder:text-muted-foreground' : ''}`} rows={4}
              placeholder="粘贴 JSON 对象、数组或 KAM 导出内容，也可拖入多个 JSON 文件。" value={input} onChange={e => setInput(e.target.value)} />
            {privacyMode && input && <p className="text-xs text-muted-foreground">隐私防护已隐藏粘贴内容（{input.length} 字符）</p>}
          </div>
          <AccountGroupField value={groups} onChange={setGroups} importing />
          <div className="grid grid-cols-2 gap-2">
            <Input type={privacyMode ? 'password' : 'text'} placeholder="批次来源（留空保留原值）" value={source} onChange={e => setSource(e.target.value)} />
            <Input type={privacyMode ? 'password' : 'text'} placeholder="标签（仅筛选，不影响路由）" value={tags} onChange={e => setTags(e.target.value)} />
          </div>
          <p className="text-xs text-muted-foreground">直接导入只保存；验活会查询余额，失败自动清理。两者均不测试模型和对话。</p>
          {isError ? <p>读取账号列表失败，请刷新后重试。</p> : preparing && <p>正在检查…</p>}
          {!!rows.length && <p>共 {rows.length} 条 · 可导入 {stats.ready} · 无效 {stats.invalid} · 重复 {stats.duplicate} · 跳过 {stats.skipped}</p>}
        </>}
        {!preview && <div className="space-y-1" role="status">
          <strong>{title}</strong>
          <progress className="block w-full" value={counts.received} max={stats.ready} />
          <p>{summaryUnconfirmed
            ? `已收到 ${counts.received} 条回执，汇总待核对`
            : `已确认 ${counts.received}，${running ? '处理中' : '待核对'} ${stats.ready - counts.received}`} · 成功 {counts.success} · 失败 {counts.failed} · 服务端重复 {counts.duplicate} · 本地未提交 {rows.length - stats.ready}</p>
          {!!counts.cleanup && <p className="text-destructive">清理未确认 {counts.cleanup} 条，请按账号编号核对。</p>}
          {!running && phase !== 'done' && <p className="text-destructive">回执缺失或不一致，在途操作可能仍会完成。请刷新列表核对，不要重复提交。</p>}
        </div>}
        {pages > 1 && <div className="flex gap-3 items-center">
          <Button variant="outline" size="sm" disabled={!page} onClick={() => setPage(page - 1)}>上一页</Button>
          {page + 1} / {pages}
          <Button variant="outline" size="sm" disabled={page + 1 >= pages} onClick={() => setPage(page + 1)}>下一页</Button>
        </div>}
        <ol className="divide-y text-xs" start={page * PAGE + 1}>
          {rows.slice(page * PAGE, (page + 1) * PAGE).map((row, i) => {
            const number = page * PAGE + i
            const e = results.current.get(number)
            const state = e ? describe(e) : row.status !== 'ready' || preview ? labels[row.status] : running ? '处理中' : '待核对'
            return <li key={number} className="flex flex-wrap gap-2 py-2 break-all">
              <span className="text-muted-foreground">{number + 1}. {privacyMode ? '来源' : row.file} #{row.row} · {row.format} {!privacyMode && row.identity}</span>
              <span className={row.status === 'invalid' || e?.status === 'failed' ? 'text-destructive' : ''}>{state} {row.note} {e?.credentialId != null && `账号 #${e.credentialId}`}</span>
            </li>
          })}
        </ol>
      </div>
      <DialogFooter>
        {running ? <Button variant="destructive" onClick={() => abort.current?.abort()}>停止导入</Button> : <Button variant="outline" onClick={() => onOpenChange(false)}>{preview ? '取消' : '关闭'}</Button>}
        {preview && <>
          <Button variant="outline" disabled={blocked} onClick={() => start(false)}>直接导入（不验活）</Button>
          <Button disabled={blocked} onClick={() => start(true)}>开始导入并验活</Button>
        </>}
      </DialogFooter>
    </DialogContent>
  </Dialog>
}
