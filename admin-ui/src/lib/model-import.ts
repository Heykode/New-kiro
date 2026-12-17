import type { CustomModelItem } from '../types/api'

// 路由按展示 ID 匹配，不同别名可以使用相同 backendId。
export function previewModelImport(raw: string, existing: CustomModelItem[]) {
  const models: CustomModelItem[] = []
  const issues: string[] = []
  const seen = new Set(existing.map(m => m.id.trim().toLowerCase()))
  const validLimit = (n: unknown) => n == null || (typeof n === 'number' && Number.isInteger(n) && n > 0 && n <= 2147483647)
  let input
  try { input = JSON.parse(raw) } catch { return { models, issues: ['JSON 格式无效'] } }
  const items: unknown[] = Array.isArray(input) ? input : Array.isArray(input?.models) ? input.models : [input]
  for (const [i, item] of items.entries()) {
    const m = item as Partial<CustomModelItem> | null
    if (typeof m?.id !== 'string' || !m.id.trim() || typeof m.backendId !== 'string' || !m.backendId.trim() ||
        !validLimit(m.contextWindow) || !validLimit(m.maxTokens) ||
        (m.supportsReasoning != null && typeof m.supportsReasoning !== 'boolean') ||
        (m.displayName != null && typeof m.displayName !== 'string') || (m.ownedBy != null && typeof m.ownedBy !== 'string')) {
      issues.push(`第 ${i+1} 条：无效模型字段`)
      continue
    }
    const id = m.id.trim(), key = id.toLowerCase()
    if (seen.has(key)) {
      issues.push(`第 ${i+1} 条：${id} 重复，保留已有配置`)
      continue
    }
    seen.add(key)
    models.push({ id, backendId: m.backendId.trim(), supportsReasoning: m.supportsReasoning ?? false,
      contextWindow: m.contextWindow ?? undefined, maxTokens: m.maxTokens ?? undefined,
      displayName: m.displayName?.trim(), ownedBy: m.ownedBy?.trim() })
  }
  return { models, issues }
}
