import { useState } from 'react'
import { useQuery } from '@tanstack/react-query'
import { getPeriodReport } from '@/api/stats'
import { cacheHitRate, formatCacheHitRate } from '@/lib/cache-statistics'
import { Button } from '@/components/ui/button'
import { reportWindow } from '@/lib/report-period'
import { storage } from '@/lib/storage'
import type { StatsFilter } from '@/types/api'

export function PeriodReport({ filter, clientKeys }: { filter: StatsFilter; clientKeys: {id: number; name: string}[] }) {
  const keyNames = new Map(storage.getCredentialPrivacyMode() ? [] : clientKeys.map(k => [k.id, k.name] as const))
  const [expanded, setExpanded] = useState(false)
  const [monthly, setMonthly] = useState(false)
  const [byKey, setByKey] = useState(false)
  const [date, setDate] = useState(() => {
    const now = new Date()
    return new Date(now.getTime() - now.getTimezoneOffset() * 60000).toISOString().slice(0, 10)
  })
  const period = reportWindow(date, monthly)
  const dimension = byKey ? 'key' : 'account'
  const query = useQuery({
    queryKey: ['stats', 'period', dimension, period, filter],
    enabled: expanded && !!period,
    queryFn: async () => {
      if (!period) throw new Error('日期不完整')
      return getPeriodReport(period, dimension, filter)
    },
    retry: false,
  })
  const report = query.isSuccess ? query.data : undefined
  const rows = report?.rows ?? []
  const total = rows.reduce((sum, row) => sum + row.credits, 0)
  const partial = report && (report.missingDays.length > 0 || report.invalidRecords > 0 ||
    (!!filter.group && report.unknownGroupCalls > 0) || (period && period.endDate >= report.asOf))
  return <details className="mb-4 rounded-xl border bg-card" onToggle={e => setExpanded(e.currentTarget.open)}>
    <summary className="cursor-pointer p-4 text-sm font-semibold">用量报表 · 日报 / 月报</summary>
    <div className="space-y-3 px-4 pb-4 text-sm">
      <div className="flex flex-wrap items-center gap-2">
        <select className="rounded-md border bg-background p-2" value={monthly ? 'month' : 'day'} onChange={e => setMonthly(e.target.value === 'month')} aria-label="报表周期">
          <option value="day">日报</option><option value="month">月报</option>
        </select>
        <input type={monthly ? 'month' : 'date'} className="rounded-md border bg-background p-2" aria-label="统计日期" value={monthly ? date.slice(0, 7) : date} onChange={e => setDate(e.target.value && monthly ? `${e.target.value}-01` : e.target.value)} />
        <select className="rounded-md border bg-background p-2" value={byKey ? 'key' : 'account'} onChange={e => setByKey(e.target.value === 'key')} aria-label="汇总维度">
          <option value="account">按账号</option><option value="key">按客户端 Key</option>
        </select>
        <Button variant="outline" size="sm" disabled={query.isFetching || !period} onClick={() => void query.refetch()}>刷新</Button>
        {query.isSuccess && rows.length > 0 && <strong className="ml-auto tabular-nums">{partial ? '已记录小计' : '归档合计'} · {total.toFixed(4)} Credit</strong>}
      </div>
      <p className="text-xs text-muted-foreground">按服务端自然日统计，沿用上方 Key 和分组筛选。分组取调用时的绑定。缺失日期不按零消耗计算。</p>
      {report && <div className="break-words text-xs text-muted-foreground space-y-1">
        <p>截至 {report.asOf} · 有记录 {report.coveredDays.length} 天{period && period.endDate >= report.asOf && ' · 所选周期尚未结束'}</p>
        {report.missingDays.length > 0 && <details className="text-amber-700 dark:text-amber-400">
          <summary className="cursor-pointer">{report.missingDays.length} 天没有日志或归档，无法确认是否有调用</summary>
          <p>{report.missingDays.join('、')}</p>
        </details>}
        {report.invalidRecords > 0 && <p role="alert">{report.invalidRecords} 条记录无法解析，统计不完整。</p>}
        {report.unknownGroupCalls > 0 && <p>历史记录中有 {report.unknownGroupCalls} 次调用的分组未知，{filter.group ? '未计入当前分组' : '已计入未筛选的总数'}。</p>}
      </div>}
      {!period ? '请选择日期' : query.isError ? '报表加载失败，请重试。' : query.isPending ? '正在汇总…' : !rows.length ? '所选时段没有留存记录。' :
        <div className="max-h-80 overflow-auto"><table className="w-full whitespace-nowrap text-right text-xs tabular-nums">
          <thead className="sticky top-0 bg-card text-muted-foreground"><tr>{['来源','请求','失败','输入','输出','缓存写入','缓存读取','估算命中率','Credit'].map(h => <th className="p-2 first:text-left" key={h}>{h}</th>)}</tr></thead>
          <tbody>{rows.map(row => <tr key={row.id} className="border-t">
            <td className="p-2 text-left">{byKey ? (row.id === 0 ? '系统 Key' : `${keyNames.get(row.id) || 'Key'} #${row.id}`) : (row.id === 0 ? '未命中账号' : `账号 #${row.id}`)}</td>
            {[row.calls, row.errors, row.inputTokens, row.outputTokens, row.cacheCreationTokens, row.cacheReadTokens].map((n,i) => <td key={i} className="p-2">{n?.toLocaleString() ?? '—'}</td>)}
            <td className="p-2">{formatCacheHitRate(cacheHitRate(row))}</td><td className="p-2">{row.credits?.toFixed(4) ?? '—'}</td>
          </tr>)}</tbody>
        </table></div>}
    </div>
  </details>
}
