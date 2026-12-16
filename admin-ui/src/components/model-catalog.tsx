import { useState } from 'react'
import { useQuery } from '@tanstack/react-query'
import { listClientKeys } from '@/api/client-keys'
import { getModelCatalog } from '@/api/stats'
import { Button } from '@/components/ui/button'
import { Dialog, DialogContent, DialogHeader, DialogTitle } from '@/components/ui/dialog'
import { AvailableModelsDialog } from '@/components/available-models-dialog'
import { analyzeCatalog, type CatalogRow } from '@/lib/model-catalog'

export function ModelCatalog({ privacyMode }: { privacyMode: boolean }) {
  const [open, setOpen] = useState(false)
  return <>
    <Button size="sm" variant="outline" onClick={() => setOpen(true)}>模型对比与 Key 预览</Button>
    <Dialog open={open} onOpenChange={setOpen}>
      <DialogContent className="sm:max-w-4xl max-h-[90dvh] overflow-y-auto">
        <DialogHeader><DialogTitle>模型对比与 Key 预览</DialogTitle></DialogHeader>
        {open && <CatalogBody privacyMode={privacyMode} />}
      </DialogContent>
    </Dialog>
  </>
}

function CatalogBody({ privacyMode }: { privacyMode: boolean }) {
  const [keyId, setKeyId] = useState('')
  const [query, setQuery] = useState('')
  const [selected, setSelected] = useState<number | null>(null)
  const keys = useQuery({ queryKey: ['client-keys', undefined], queryFn: () => listClientKeys() })
  const catalog = useQuery({ queryKey: ['model-catalog'], queryFn: getModelCatalog, retry: false })
  const key = keys.data?.keys.find(k => String(k.id) === keyId)
  const missing = !!keyId && (!key || keys.isError)
  const { rows, models, usable, unknown } = analyzeCatalog(catalog.data ?? [], key?.group, missing || !!key?.disabled)
  const visible = rows.filter(r => `${r.id} ${privacyMode ? '' : r.groups.join(' ')} ${r.models?.join(' ') ?? ''}`.toLowerCase().includes(query.trim().toLowerCase()))
  return <div className="space-y-4 text-sm">
    <div className="flex flex-wrap items-center gap-2">
      <select aria-label="客户端 Key" className="w-full sm:w-64 rounded-md border bg-background p-2" value={keyId} onChange={e => setKeyId(e.target.value)}>
        <option value="">全部账号</option>
        {keys.data?.keys.map(k => <option key={k.id} value={k.id}>#{k.id} {privacyMode ? '已隐藏' : `${k.name} · ${k.group || '不限分组'}`}{k.disabled && '（已停用）'}</option>)}
      </select>
      <input aria-label="筛选账号或模型" className="min-w-32 flex-1 rounded-md border bg-background p-2" placeholder="账号编号、分组或模型" value={query} onChange={e => setQuery(e.target.value)} />
      <Button variant="outline" size="sm" onClick={() => { void catalog.refetch(); void keys.refetch() }}>刷新缓存视图</Button>
    </div>
    {keys.isError && <p role="alert">客户端 Key 加载失败，请刷新后重试。</p>}
    {catalog.isError || missing ? <p role="alert">目录或所选 Key 不可用，请刷新。</p> : catalog.isPending ? <p>正在读取模型目录…</p> : <>
      <div className="rounded-lg border bg-secondary/30 p-3 space-y-2">
        <p className="font-medium">{key?.disabled ? '此 Key 已停用' : `匹配 ${rows.length} 个账号 · ${usable} 个有有效目录 · ${unknown} 个待确认`}</p>
        {key && !key.disabled && rows.length === 0 && <p className="text-amber-600">没有匹配分组的账号，请检查 Key 绑定和账号分组。</p>}
        <p className="text-xs text-muted-foreground">仅按分组和已有目录预览。排除停用、冷却及过期目录，不代表剩余额度或实际对话权限。点击单个账号的「查询」才会访问上游。</p>
        <div className="flex flex-wrap gap-1.5">{models.map(([model, count]) => <span key={model} className="rounded border bg-background px-2 py-1 text-xs">{model} · {count}/{usable}</span>)}</div>
      </div>
      <div className="max-h-[45vh] overflow-y-auto divide-y">
        {visible.map(r => <div key={r.id} className="grid grid-cols-[7rem_1fr_auto] items-center gap-2 py-3">
          <div><b>#{r.id}</b><div className="break-words text-xs text-muted-foreground">{privacyMode ? '分组已隐藏' : r.groups.join('、') || '未分组'}</div></div>
          <div className="min-w-0 text-xs"><p className="text-muted-foreground">{catalogStatus(r)}</p><p className="break-words">{r.models?.join(' · ')}</p></div>
          <Button size="sm" variant="outline" disabled={r.disabled || r.cooling || !!key?.disabled} onClick={() => setSelected(r.id)}>查询</Button>
        </div>)}
        {visible.length === 0 && <p className="py-3 text-muted-foreground">暂无匹配账号</p>}
      </div>
    </>}
    {selected !== null && <AvailableModelsDialog credentialId={selected} open onOpenChange={v => { if (!v) { setSelected(null); void catalog.refetch() } }} />}
  </div>
}

function catalogStatus(row: CatalogRow) {
  const state = row.disabled ? '已停用 · ' : row.cooling ? '冷却中 · ' : ''
  if (row.ageSecs === null) return state + '未查询'
  return `${state}${row.stale ? '已过期' : '已缓存'} · ${row.ageSecs < 60 ? '刚刚' : `${Math.floor(row.ageSecs / 60)} 分钟前`} · ${row.models?.length ?? 0} 个模型`
}
