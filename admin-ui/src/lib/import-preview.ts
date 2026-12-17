import type { AddCredentialRequest, CredentialsStatusResponse, CredentialMetadata } from '@/types/api'
import { normalizeImportAuthMethod, sha256Hex, maskEmail } from '@/lib/utils'
import { MAX_CONCURRENCY, normalizeImportMaxConcurrency } from '@/lib/concurrency'
import { metadataFieldDefault, metadataFieldValues } from '@/components/credential-metadata-field'

export type ImportFormat = 'auto' | 'json' | 'kam'
export interface ImportSource { name: string; text?: string }
export interface PreviewRow {
  file: string
  row: number
  format: string
  identity?: string
  status: 'ready' | 'invalid' | 'duplicate' | 'skipped'
  note?: string
  request?: AddCredentialRequest
}

function object(value: unknown): value is Record<string, unknown> {
  return value !== null && typeof value === 'object' && !Array.isArray(value)
}
function text(value: unknown) { return typeof value === 'string' ? value.trim() || undefined : undefined }

function parseRow(input: unknown, kam: boolean, skipErrors: boolean, existing: CredentialsStatusResponse): Partial<PreviewRow> {
  if (!object(input)) return { note: '应为账号对象' }
  if (input.credentials != null && (!kam || !object(input.credentials))) return { note: '请检查嵌套格式或选择 KAM' }
  const c = object(input.credentials) ? input.credentials : input
  const error = input.status === 'error' || input.disabled === true || c.status === 'error' || c.disabled === true
  if (error && skipErrors) return { status: 'skipped', note: '来源标记异常或停用' }
  const raw = text(c.authMethod)
  const key = text(c.kiroApiKey)
  const api = !!key || raw === 'api_key'
  const refreshToken = text(c.refreshToken)
  if (api ? !key : !refreshToken) return { note: api ? '缺少 kiroApiKey' : '缺少 refreshToken' }
  const groups = input.groups ?? c.groups
  if (groups != null && (!Array.isArray(groups) || groups.some(x => typeof x !== 'string'))) return { note: '分组应为字符串数组' }
  const maxConcurrency = normalizeImportMaxConcurrency(c.maxConcurrency)
  if ((maxConcurrency ?? 0) > MAX_CONCURRENCY) return { note: '并发上限超出范围' }
  const priority = input.priority ?? c.priority ?? 0
  if (typeof priority !== 'number' || !Number.isInteger(priority) || priority < 0 || priority > 0xffffffff) return { note: '优先级无效' }
  const schema = existing.metadataSchema
  const meta = input.metadata ?? c.metadata ?? {}
  if (!object(meta)) return { note: '元数据应为对象' }
  const metadata = { ...meta } as CredentialMetadata
  for (const [field, fallback] of [['type', 'normal'], ['saleStatus', 'not_for_sale']]) {
    const value = meta[field] ?? metadataFieldDefault(schema, field, fallback)
    const choices = metadataFieldValues(schema, field)
    if (typeof value !== 'string' || (choices.length && !choices.includes(value))) return { note: `metadata.${field} 不符合当前定义` }
    metadata[field] = value
  }
  if (metadata.salePrice != null && (typeof metadata.salePrice !== 'number' || metadata.salePrice < 0)) return { note: '价格无效' }
  const email = text(input.email) ?? text(c.email)
  const request: AddCredentialRequest = {
    email, priority, groups: groups ?? undefined, maxConcurrency, metadata,
    endpoint: text(c.endpoint), sourceChannel: text(input.sourceChannel) ?? text(c.sourceChannel),
    authRegion: text(c.authRegion) ?? text(c.region), apiRegion: text(c.apiRegion),
    machineId: text(input.machineId) ?? text(c.machineId),
    proxyUrl: text(c.proxyUrl), proxyUsername: text(c.proxyUsername), proxyPassword: text(c.proxyPassword),
  }
  if (api) {
    request.authMethod = 'api_key'
    request.kiroApiKey = key
  } else {
    const clientId = text(c.clientId), clientSecret = text(c.clientSecret), tokenEndpoint = text(c.tokenEndpoint)
    const normalized = normalizeImportAuthMethod(raw, { tokenEndpoint, clientId, clientSecret })
    if (normalized.error) return { note: normalized.error }
    const external = normalized.authMethod === 'external_idp'
    const expires = typeof c.expiresAt === 'number' ? new Date(c.expiresAt) : null
    Object.assign(request, {
      refreshToken, authMethod: normalized.authMethod, clientId, clientSecret: external ? undefined : clientSecret,
      tokenEndpoint, issuerUrl: text(c.issuerUrl), scopes: text(c.scopes), startUrl: text(c.startUrl),
      provider: text(c.provider) ?? text(input.idp) ?? (external ? 'AzureAD' : undefined),
      ...(kam && { accessToken: text(c.accessToken), profileArn: text(c.profileArn),
        expiresAt: expires && !isNaN(expires.getTime()) ? expires.toISOString() : text(c.expiresAt) }),
    })
  }
  return { status: 'ready', request, identity: maskEmail(email), note: error ? '来源标记异常或停用' : undefined }
}

export async function previewImport(sources: ImportSource[], format: ImportFormat, skipErrors: boolean, existing: CredentialsStatusResponse) {
  const rows: PreviewRow[] = []
  for (const { name, text: content } of sources) {
    const base = { file: name, row: 1, status: 'invalid' as const, format: 'JSON' }
    let parsed: unknown
    try { parsed = JSON.parse(content?.replace(/^\uFEFF/, '') ?? '') }
    catch { rows.push({ ...base, note: content == null ? '文件读取失败' : 'JSON 格式错误' }); continue }
    const wrapped = object(parsed) && Array.isArray(parsed.accounts)
    const items = wrapped && object(parsed) ? parsed.accounts as unknown[] : Array.isArray(parsed) ? parsed : [parsed]
    if (!items.length) rows.push({ ...base, note: '空列表' })
    items.forEach((item, i) => {
      const kam = format === 'kam' || (format === 'auto' && (wrapped || (object(item) && ('credentials' in item || 'idp' in item || 'accessToken' in item))))
      rows.push({ ...base, row: i + 1, format: kam ? 'KAM' : 'JSON', ...parseRow(item, kam, skipErrors, existing) })
    })
  }
  const known = new Set(existing.credentials.flatMap(c => [c.apiKeyHash && `k:${c.apiKeyHash}`, c.refreshTokenHash && `r:${c.refreshTokenHash}`]))
  const seen = new Map<string, number>()
  const hashes = await Promise.all(rows.map(async ({ request: r }) => r && (r.kiroApiKey ? `k:${await sha256Hex(r.kiroApiKey)}` : `r:${await sha256Hex(r.refreshToken!)}`)))
  hashes.forEach((hash, i) => {
    if (!hash) return
    if (known.has(hash) || seen.has(hash)) {
      rows[i] = { ...rows[i], status: 'duplicate', request: undefined, note: known.has(hash) ? '库中已有' : `与本批第 ${seen.get(hash)} 条重复` }
    } else seen.set(hash, i + 1)
  })
  return rows
}
