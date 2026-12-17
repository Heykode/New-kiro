import { useEffect, useRef, useState } from 'react'
import {
  AlertCircle,
  Boxes,
  CheckCircle2,
  Clock3,
  Loader2,
  Play,
  Radio,
  RefreshCw,
} from 'lucide-react'
import {
  Dialog,
  DialogContent,
  DialogHeader,
  DialogTitle,
} from '@/components/ui/dialog'
import { Badge } from '@/components/ui/badge'
import { Button } from '@/components/ui/button'
import {
  useCredentialModels,
  useCurrentCredentialModels,
  useTestModel,
} from '@/hooks/use-credentials'
import { formatNumber, parseError } from '@/lib/utils'
import { compareModelIds } from '@/lib/model-catalog'
import type {
  AvailableModelItem,
  AvailableModelsResponse,
  ModelTestResponse,
} from '@/types/api'

interface AvailableModelsDialogProps {
  credentialId?: number | null
  open: boolean
  onOpenChange: (open: boolean) => void
}

type ModelTestResult =
  | { status: 'success'; data: ModelTestResponse }
  | { status: 'error'; message: string }

function formatSelectionSource(data: AvailableModelsResponse) {
  switch (data.selectionMode) {
    case 'specified':
      return `指定凭据 #${data.id}`
    case 'priority':
      return `优先级选择凭据 #${data.id}`
    case 'balanced':
      return `均衡选择凭据 #${data.id}`
  }
}

/** 毫秒时间戳 → 简短相对时间（如"刚刚"、"1分钟前"、"5分钟前"） */
function relativeTime(ms: number): string {
  const diffSecs = Math.max(0, Math.floor((Date.now() - ms) / 1000))
  if (diffSecs < 10) return '刚刚'
  if (diffSecs < 60) return `${diffSecs} 秒前`
  const mins = Math.floor(diffSecs / 60)
  if (mins < 60) return `${mins} 分钟前`
  const hours = Math.floor(mins / 60)
  if (hours < 24) return `${hours} 小时前`
  const days = Math.floor(hours / 24)
  return `${days} 天前`
}

export function AvailableModelsDialog({
  credentialId,
  open,
  onOpenChange,
}: AvailableModelsDialogProps) {
  const fixedCredentialId = typeof credentialId === 'number' ? credentialId : null
  const credentialQuery = useCredentialModels(open ? fixedCredentialId : null)
  const currentQuery = useCurrentCredentialModels(open && fixedCredentialId === null)
  const query = fixedCredentialId === null ? currentQuery : credentialQuery
  const testMutation = useTestModel()
  const requestSequence = useRef(0)
  const [testingModelId, setTestingModelId] = useState<string | null>(null)
  const [testResults, setTestResults] = useState<Record<string, ModelTestResult>>({})

  useEffect(() => {
    requestSequence.current += 1
    setTestingModelId(null)
    setTestResults({})
  }, [open, fixedCredentialId])

  const handleTest = async (modelId: string) => {
    const sequence = ++requestSequence.current
    setTestingModelId(modelId)
    setTestResults((current) => {
      const next = { ...current }
      delete next[modelId]
      return next
    })

    try {
      const data = await testMutation.mutateAsync({ modelId, credentialId: fixedCredentialId })
      if (requestSequence.current !== sequence) return
      setTestResults((current) => ({
        ...current,
        [modelId]: { status: 'success', data },
      }))
    } catch (error) {
      if (requestSequence.current !== sequence) return
      const parsed = parseError(error)
      const message = parsed.detail
        ? `${parsed.title}: ${parsed.detail}`
        : parsed.title
      setTestResults((current) => ({
        ...current,
        [modelId]: { status: 'error', message },
      }))
    } finally {
      if (requestSequence.current === sequence) setTestingModelId(null)
    }
  }

  const handleRefresh = () => {
    requestSequence.current += 1
    setTestingModelId(null)
    setTestResults({})
    void query.refetch()
  }

  const title = fixedCredentialId === null
    ? '账号池可用模型'
    : `凭据 #${fixedCredentialId} 可用模型`

  return (
    <Dialog open={open} onOpenChange={onOpenChange}>
      <DialogContent className="max-h-[calc(100dvh-2rem)] grid-rows-[auto_minmax(0,1fr)] overflow-hidden sm:max-w-2xl">
        <DialogHeader className="pr-8">
          <div className="flex min-w-0 items-center justify-between gap-3">
            <DialogTitle className="flex min-w-0 items-center gap-2">
              <Boxes className="h-4 w-4 shrink-0" />
              <span className="truncate">{title}</span>
            </DialogTitle>
            <Button
              type="button"
              size="icon"
              variant="ghost"
              className="h-8 w-8 shrink-0"
              disabled={query.isFetching || testingModelId !== null}
              onClick={handleRefresh}
              title="刷新模型列表"
            >
              <RefreshCw className={query.isFetching ? 'animate-spin' : ''} />
            </Button>
          </div>
          {query.data && (
            <div className="flex items-center gap-2 text-xs text-muted-foreground">
              <span>{formatSelectionSource(query.data)}，共 {query.data.models.length} 个模型</span>
              {query.dataUpdatedAt > 0 && (
                <span className="inline-flex items-center gap-1 text-[11px]">
                  <Radio className="h-3 w-3 text-emerald-500" />
                  <span className="tabular-nums" title={new Date(query.dataUpdatedAt).toLocaleString('zh-CN')}>
                    {query.isError ? '上次成功' : '更新于'} · {relativeTime(query.dataUpdatedAt)}
                  </span>
                </span>
              )}
            </div>
          )}
          <p className="text-xs text-muted-foreground">
            {fixedCredentialId === null ? '账号池测试由调度选择账号，实际账号见结果。' : `仅测试凭据 #${fixedCredentialId}，失败不切换账号。`}
            测试可能产生用量，不验证客户端 Key。
          </p>
        </DialogHeader>

        <div className="min-h-0 overflow-y-auto pr-1">
          {query.isLoading && !query.data && (
            <div className="flex items-center justify-center py-10 text-muted-foreground">
              <Loader2 className="h-7 w-7 animate-spin" />
              <span className="sr-only">正在加载模型</span>
            </div>
          )}

          {query.error && <QueryError error={query.error} />}

          {fixedCredentialId !== null && open && query.data && (
            <LocalComparison key={fixedCredentialId} models={query.data.models} cached={query.isError || query.isFetching} />
          )}

          {query.data && query.data.models.length === 0 && (
            <div className="py-10 text-center text-sm text-muted-foreground">
              本次目录未列出模型，无法由此判断对话权限
            </div>
          )}

          {query.data && query.data.models.length > 0 && (
            <div className="space-y-2">
              {query.data.models.map((model) => (
                <ModelRow
                  key={model.modelId}
                  model={model}
                  result={testResults[model.modelId]}
                  testing={testingModelId === model.modelId}
                  testDisabled={testingModelId !== null || query.isFetching || query.isError || (fixedCredentialId !== null && query.data.id !== fixedCredentialId)}
                  onTest={() => handleTest(model.modelId)}
                />
              ))}
            </div>
          )}
        </div>
      </DialogContent>
    </Dialog>
  )
}

function LocalComparison({ models, cached }: { models: AvailableModelItem[]; cached: boolean }) {
  const [value, setValue] = useState('')
  const ids = value.trim().split(/[\s,，]+/).filter(Boolean)
  const valid = ids.length > 0 && ids.every(id => /^[a-zA-Z0-9][a-zA-Z0-9._:/+-]{0,127}$/.test(id))
  const delta = valid ? compareModelIds(models.map(m => m.modelId), ids) : null
  return <details className="mb-3 rounded-md border p-3 text-xs">
    <summary className="cursor-pointer font-medium">与同一账号的 CLI 模型列表对比</summary>
    <p className="my-2 text-muted-foreground">粘贴同一账号在 CLI 中列出的模型 ID，每行一个。仅在此窗口比较，不上传、不保存。差异只表示目录不同。</p>
    <textarea className="w-full rounded border bg-background p-2 font-mono" rows={3} aria-label="CLI 模型 ID"
      autoComplete="off" spellCheck={false} maxLength={16000} value={value} onChange={e => setValue(e.target.value)} />
    {ids.length > 0 && !valid && <p role="alert">请输入纯模型 ID。</p>}
    {delta && <div className="space-y-1 break-words pt-2">
      <p>{cached ? '使用上次成功的 IDE 目录' : '使用本次 IDE 目录'} · 共同列出 {delta.common.length} 个</p>
      <p>仅 IDE 列出：{delta.leftOnly.join('、') || '无'}</p>
      <p>仅手动输入的 CLI 列出：{delta.rightOnly.join('、') || '无'}</p>
    </div>}
  </details>
}

function QueryError({ error }: { error: unknown }) {
  const parsed = parseError(error)

  return (
    <div className="space-y-2 py-8 text-center">
      <div className="flex items-center justify-center gap-2 font-medium text-destructive">
        <AlertCircle className="h-5 w-5" />
        <span>{parsed.title}</span>
      </div>
      {parsed.detail && (
        <div className="px-4 text-sm text-muted-foreground">{parsed.detail}</div>
      )}
    </div>
  )
}

function ModelRow({
  model,
  result,
  testing,
  testDisabled,
  onTest,
}: {
  model: AvailableModelItem
  result?: ModelTestResult
  testing: boolean
  testDisabled: boolean
  onTest: () => void
}) {
  const isDirectlyTestable = model.modelId.toLowerCase() !== 'auto'

  return (
    <div className="rounded-md border border-border/60 bg-secondary/30 px-3 py-3">
      <div className="flex items-start justify-between gap-3">
        <div className="min-w-0 flex-1">
          <div className="break-words text-sm font-medium">
            {model.modelName || model.modelId}
          </div>
          {model.modelName && model.modelName !== model.modelId && (
            <div className="mt-0.5 break-all font-mono text-[11px] text-muted-foreground">
              {model.modelId}
            </div>
          )}
        </div>
        <Button
          type="button"
          size="sm"
          variant="outline"
          className="shrink-0"
          disabled={testDisabled || !isDirectlyTestable}
          onClick={onTest}
          title={isDirectlyTestable ? '发送真实模型请求' : '自动路由模型不可直接测试'}
        >
          {testing ? <Loader2 className="animate-spin" /> : <Play />}
          {testing ? '测试中' : isDirectlyTestable ? '真实测试' : '不可直测'}
        </Button>
      </div>

      {(model.rateMultiplier != null ||
        model.maxInputTokens != null ||
        model.maxOutputTokens != null ||
        (model.supportedEfforts?.length ?? 0) > 0) && (
        <div className="mt-2 flex flex-wrap gap-1.5">
          {model.rateMultiplier != null && (
            <Badge variant="secondary" className="tabular-nums">
              {formatRate(model.rateMultiplier)} {model.rateUnit || 'Credit'}
            </Badge>
          )}
          {model.maxInputTokens != null && (
            <Badge variant="secondary" className="tabular-nums">
              输入 {formatNumber(model.maxInputTokens)}
            </Badge>
          )}
          {model.maxOutputTokens != null && (
            <Badge variant="secondary" className="tabular-nums">
              输出 {formatNumber(model.maxOutputTokens)}
            </Badge>
          )}
          {(model.supportedEfforts?.length ?? 0) > 0 && (
            <Badge variant="secondary" title="上游声明支持的 effort 档位">
              effort {model.supportedEfforts!.join(' / ')}
            </Badge>
          )}
        </div>
      )}

      {model.description && (
        <div className="mt-2 break-words text-xs leading-relaxed text-muted-foreground">
          {model.description}
        </div>
      )}

      {result && <TestResult result={result} />}
    </div>
  )
}

function TestResult({ result }: { result: ModelTestResult }) {
  if (result.status === 'error') {
    return (
      <div className="mt-3 flex items-start gap-2 border-t border-destructive/20 pt-3 text-xs text-destructive">
        <AlertCircle className="mt-0.5 h-4 w-4 shrink-0" />
        <span className="min-w-0 break-words">{result.message}</span>
      </div>
    )
  }

  const { data } = result
  return (
    <div className="mt-3 space-y-2 border-t border-emerald-500/20 pt-3 text-xs">
      <div className="flex flex-wrap items-center gap-x-3 gap-y-1 text-muted-foreground">
        <span className="flex items-center gap-1 font-medium text-emerald-600">
          <CheckCircle2 className="h-4 w-4" />请求成功
        </span>
        <span>实际凭据 #{data.credentialId}</span>
        <span className="flex items-center gap-1 tabular-nums">
          <Clock3 className="h-3.5 w-3.5" />{data.latencyMs} ms
        </span>
        {data.creditUsage != null && (
          <span className="tabular-nums">
            {formatCredit(data.creditUsage)} {data.creditUnit || 'credits'}
          </span>
        )}
      </div>
      <pre className="max-h-32 overflow-auto whitespace-pre-wrap break-words font-mono text-[11px] leading-relaxed text-foreground">
        {data.responseText}
      </pre>
    </div>
  )
}

/** 倍率：整数不带小数，其余最多保留 2 位（1 → "1x"，1.3 → "1.3x"，0.25 → "0.25x"） */
function formatRate(value: number) {
  return `${Number(value.toFixed(2))}x`
}

function formatCredit(value: number) {
  return value.toLocaleString('zh-CN', { maximumFractionDigits: 6 })
}
