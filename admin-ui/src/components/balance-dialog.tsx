import { useQuery } from '@tanstack/react-query'
import { getModelCatalog } from '@/api/stats'
import {
  Dialog,
  DialogContent,
  DialogHeader,
  DialogTitle,
} from '@/components/ui/dialog'
import { Progress } from '@/components/ui/progress'
import { useCredentialBalance } from '@/hooks/use-credentials'
import { parseError } from '@/lib/utils'

interface BalanceDialogProps {
  initialQuota?: import('@/types/api').CredentialStatusItem['initialQuota']
  credentialId: number | null
  open: boolean
  onOpenChange: (open: boolean) => void
}

export function BalanceDialog({ initialQuota, credentialId, open, onOpenChange }: BalanceDialogProps) {
  const catalog = useQuery({ queryKey: ['model-catalog', credentialId], queryFn: () => getModelCatalog(credentialId!), enabled: open && credentialId !== null, retry: false })
  const row = catalog.data?.find(item => item.id === credentialId)
  const details = new Map(row?.details?.map(m => [m.modelId, m]))
  const { data: balance, isLoading, error } = useCredentialBalance(credentialId)

  const formatDate = (timestamp: number | null) => {
    if (!timestamp) return '未知'
    return new Date(timestamp * 1000).toLocaleString('zh-CN')
  }

  const formatNumber = (num: number) => {
    return num.toLocaleString('zh-CN', { minimumFractionDigits: 2, maximumFractionDigits: 2 })
  }

  // 超额时 remaining 为负、usagePercentage > 100，给出带正负号的展示
  const formatSigned = (num: number) => {
    const abs = Math.abs(num)
    const formatted = abs.toLocaleString('zh-CN', {
      minimumFractionDigits: 2,
      maximumFractionDigits: 2,
    })
    return num < 0 ? `-$${formatted}` : `$${formatted}`
  }

  return (
    <Dialog open={open} onOpenChange={onOpenChange}>
      <DialogContent className="sm:max-w-md max-h-[90dvh] overflow-y-auto">
        <DialogHeader>
          <DialogTitle>
            凭据 #{credentialId} 余额信息
          </DialogTitle>
        </DialogHeader>

        {isLoading && (
          <div className="flex items-center justify-center py-8">
            <div className="animate-spin rounded-full h-8 w-8 border-b-2 border-primary"></div>
          </div>
        )}

        {error && (() => {
          const parsed = parseError(error)
          return (
            <div className="py-6 space-y-3">
              <div className="flex items-center justify-center gap-2 text-red-500">
                <svg className="h-5 w-5" viewBox="0 0 20 20" fill="currentColor">
                  <path fillRule="evenodd" d="M10 18a8 8 0 100-16 8 8 0 000 16zM8.707 7.293a1 1 0 00-1.414 1.414L8.586 10l-1.293 1.293a1 1 0 101.414 1.414L10 11.414l1.293 1.293a1 1 0 001.414-1.414L11.414 10l1.293-1.293a1 1 0 00-1.414-1.414L10 8.586 8.707 7.293z" clipRule="evenodd" />
                </svg>
                <span className="font-medium">{parsed.title}</span>
              </div>
              {parsed.detail && (
                <div className="text-sm text-muted-foreground text-center px-4">
                  {parsed.detail}
                </div>
              )}
            </div>
          )
        })()}

        {balance && (
          <div className="space-y-4">
            <p className="text-xs text-muted-foreground">{error ? '上次余额' : '余额采集时间'}：{formatDate(balance.observedAt ?? null)}</p>
            {/* 订阅类型 */}
            <div className="text-center">
              <span className="text-lg font-semibold">
                {balance.subscriptionTitle || '未知订阅类型'}
              </span>
            </div>

            {/* 使用进度 */}
            <div className="space-y-2">
              <div className="flex justify-between text-sm">
                <span>已使用: ${formatNumber(balance.currentUsage)}</span>
                <span>限额: ${formatNumber(balance.usageLimit)}</span>
              </div>
              <Progress value={balance.usagePercentage} />
              <div className="text-center text-sm text-muted-foreground">
                {balance.usagePercentage.toFixed(1)}% 已使用
              </div>
            </div>

            {/* 详细信息 */}
            <div className="grid grid-cols-2 gap-4 pt-4 border-t text-sm">
              <div>
                <span className="text-muted-foreground">
                  {balance.remaining < 0 ? '已超额：' : '剩余额度：'}
                </span>
                <span
                  className={`font-medium ${
                    balance.remaining < 0
                      ? 'text-red-600 dark:text-red-400'
                      : balance.remaining === 0
                      ? 'text-amber-600 dark:text-amber-400'
                      : 'text-green-600'
                  }`}
                >
                  {formatSigned(balance.remaining)}
                </span>
              </div>
              <div>
                <span className="text-muted-foreground">下次重置：</span>
                <span className="font-medium">
                  {formatDate(balance.nextResetAt)}
                </span>
              </div>
            </div>
          </div>
        )}
        <div className="border-t pt-3 space-y-2 text-sm">
          {initialQuota && <p className="text-xs text-muted-foreground">
            首次观测 · {new Date(initialQuota.observedAt).toLocaleString('zh-CN')} · 剩余 {formatNumber(initialQuota.remaining)} / {formatNumber(initialQuota.limit)} Credit
            <br />观测前本地记录（保留窗口内）：{initialQuota.localCredits == null ? '—' : `${formatNumber(initialQuota.localCredits)} Credit`}
          </p>}
          <strong>模型目录 · {row?.stale ? '已过期' : '本地缓存'}</strong>
          {row?.refreshFailed && <p className="text-xs text-amber-600">上次刷新失败，显示最近一次成功结果。</p>}
          <div className="max-h-48 space-y-1.5 overflow-y-auto text-xs text-muted-foreground">
            {catalog.isError ? '目录加载失败' : catalog.isLoading ? '正在读取…' : !row?.models ? '暂无缓存，请在模型对比中查询。' : row.models.length === 0 ? '目录为空' : row.models.map(id => {
              const model = details.get(id)
              return <div className="rounded bg-muted px-2 py-1.5 break-words" key={id}>
                <p className="font-medium text-foreground">{model?.modelName || id}</p>
                {model?.modelName && model.modelName !== id && <p>{id}</p>}
                {model?.maxInputTokens != null && <span>输入上限 {model.maxInputTokens.toLocaleString()} Token　</span>}
                {model?.maxOutputTokens != null && <span>输出上限 {model.maxOutputTokens.toLocaleString()} Token</span>}
                {(model?.rateMultiplier != null || model?.rateUnit) && <p>费率 {model.rateMultiplier != null && `${model.rateMultiplier}×`} {model.rateUnit}</p>}
                {!!model?.supportedEfforts?.length && <p>推理档位 {model.supportedEfforts.join(' / ')}</p>}
                {model?.description && <p>{model.description}</p>}
              </div>
            })}
          </div>
        </div>
      </DialogContent>
    </Dialog>
  )
}
