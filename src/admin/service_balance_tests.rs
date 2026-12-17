use super::*;
use futures::future::BoxFuture;
use std::sync::atomic::{AtomicUsize, Ordering};
use tokio::sync::Notify;

type ResultRow = Result<(BalanceResponse, Option<f64>), AdminServiceError>;
pub(super) type Fetcher = Box<dyn Fn(u64) -> BoxFuture<'static, ResultRow> + Send + Sync>;

fn row(id: u64, used: f64) -> ResultRow {
    Ok((
        BalanceResponse {
            id,
            subscription_title: None,
            current_usage: used,
            usage_limit: 100.0,
            remaining: 100.0 - used,
            usage_percentage: used,
            next_reset_at: None,
            overage_enabled: None,
            overage_capable: None,
            overage_capability_raw: None,
        },
        None,
    ))
}

fn fixture(fetch: Fetcher) -> AdminService {
    let account = KiroCredentials {
        id: Some(1),
        ..Default::default()
    };
    let manager =
        MultiTokenManager::new(Config::default(), vec![account], None, None, false).unwrap();
    let mut service = AdminService::new(Arc::new(manager), Vec::new());
    service.test_balance_fetcher = Some(fetch);
    service
}

#[tokio::test]
async fn overage_keeps_a_full_plan_available_until_the_upstream_rejects_it() {
    let service = fixture(Box::new(|id| {
        Box::pin(async move {
            let (mut balance, expiry) = row(id, 105.0)?;
            balance.overage_enabled = Some(true);
            Ok((balance, expiry))
        })
    }));
    service.get_balance(1).await.unwrap();
    let usage = crate::admin::usage_stats::UsageAggregator::new();
    let metrics = service.get_credential_pool_metrics(&usage);
    assert_eq!(metrics.available_credentials, 1);
    assert_eq!(metrics.remaining_credits, 0.0);
    let list = service.get_credentials_paged(&CredentialsQuery {
        status: Some("healthy".to_string()),
        ..Default::default()
    });
    assert_eq!(list.credentials.len(), 1);
    assert_eq!(list.state_counts.unwrap().quota, 0);
    assert!(service.disable_quota_exceeded().disabled_ids.is_empty());

    service.token_manager.report_account_throttled_for_request(
        1,
        std::time::Duration::from_secs(60),
        None,
        None,
    );
    assert_eq!(
        service
            .get_credential_pool_metrics(&usage)
            .available_credentials,
        0
    );
    assert_eq!(
        service
            .get_all_credentials()
            .state_counts
            .unwrap()
            .throttled,
        1
    );
    service
        .token_manager
        .report_quota_exhausted_for_request(1, None, None);
    let list = service.get_all_credentials();
    assert_eq!(list.state_counts.unwrap().quota, 1);
    assert_eq!(
        list.credentials[0].disabled_reason.as_deref(),
        Some("QuotaExceeded")
    );
}

#[tokio::test]
async fn bulk_disable_excludes_only_confirmed_overage_among_exhausted_plans() {
    let accounts = (1..=5)
        .map(|id| KiroCredentials {
            id: Some(id),
            ..Default::default()
        })
        .collect();
    let manager = MultiTokenManager::new(Config::default(), accounts, None, None, false).unwrap();
    let mut service = AdminService::new(Arc::new(manager), Vec::new());
    service.test_balance_fetcher = Some(Box::new(|id| {
        Box::pin(async move {
            let (mut balance, expiry) = row(id, if id == 3 { 50.0 } else { 100.0 })?;
            balance.overage_capable = Some(id != 5);
            balance.overage_enabled = match id {
                1 => Some(true),
                2 | 3 => Some(false),
                _ => None,
            };
            Ok((balance, expiry))
        })
    }));
    for id in 1..=5 {
        service.get_balance(id).await.unwrap();
    }
    let page = service.get_credentials_paged(&CredentialsQuery {
        page_size: Some(1),
        status: Some("healthy".to_string()),
        ..Default::default()
    });
    assert_eq!(page.credentials.len(), 1);
    assert_eq!(page.state_counts.unwrap().quota_disable_candidates, 3);
    let mut disabled = service.disable_quota_exceeded().disabled_ids;
    disabled.sort_unstable();
    // 4 号已用完基础额度，超额开关未知，按原版规则纳入批量禁用。
    assert_eq!(disabled, vec![2, 4, 5]);
    assert!(service.disable_quota_exceeded().disabled_ids.is_empty());
    let counts = service.get_all_credentials().state_counts.unwrap();
    assert_eq!(
        (
            counts.healthy,
            counts.quota,
            counts.quota_disable_candidates
        ),
        (2, 3, 0)
    );
}

#[tokio::test]
async fn paid_overage_preview_ignores_pagination_and_rejects_changed_membership() {
    use crate::admin::middleware::AdminState;
    use axum::{
        extract::{Query, State},
        http::StatusCode,
        response::IntoResponse,
    };

    let accounts = (1..=10)
        .map(|id| KiroCredentials {
            id: Some(id),
            ..Default::default()
        })
        .collect();
    let manager = MultiTokenManager::new(Config::default(), accounts, None, None, false).unwrap();
    let mut service = AdminService::new(Arc::new(manager), Vec::new());
    service.test_balance_fetcher = Some(Box::new(|id| {
        Box::pin(async move {
            let (mut balance, _) = row(id, 50.0)?;
            balance.overage_capable = (id != 3).then_some(id != 4);
            balance.overage_enabled = (id != 5).then_some(id == 6);
            let expired = balance_timestamp() - 1.0;
            balance.next_reset_at = (id == 7).then_some(expired);
            Ok((balance, (id == 8).then_some(expired)))
        })
    }));
    for id in 1..=9 {
        service.get_balance(id).await.unwrap();
    }
    service.token_manager.set_disabled(9, true).unwrap();
    let page = service.get_credentials_paged(&CredentialsQuery {
        page_size: Some(1),
        ..Default::default()
    });
    assert_eq!(page.credentials.len(), 1);
    let counts = serde_json::to_value(page.state_counts.unwrap()).unwrap();
    assert_eq!(counts["overageEnableCandidates"], 2);
    let revision = counts["overageEnableRevision"].as_str().unwrap();
    let (mut targets, _) = service.overage_targets();
    targets.sort_unstable();
    assert_eq!(targets, [1, 2]);

    // 同为两条，但 1 号已禁用，9 号恢复；不可用新名单代替管理员确认过的名单。
    service.token_manager.set_disabled(1, true).unwrap();
    service.token_manager.set_disabled(9, false).unwrap();
    let (mut changed, _) = service.overage_targets();
    changed.sort_unstable();
    assert_eq!(changed, [2, 9]);
    let state = AdminState::new(
        "fixture-admin",
        service,
        Arc::new(crate::admin::client_keys::ClientKeyManager::new()),
        Arc::new(crate::admin::usage_stats::UsageAggregator::new()),
        Arc::new(crate::admin::trace_db::TraceStore::open_in_memory().unwrap()),
        Arc::new(crate::admin::groups::GroupManager::new()),
    );
    let uri = "/api/admin/credentials/overage/enable-all"
        .parse()
        .unwrap();
    let response = crate::admin::handlers::enable_overage_all(
        State(state.clone()),
        Query::try_from_uri(&uri).unwrap(),
    )
    .await
    .into_response();
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);

    let uri = format!("/api/admin/credentials/overage/enable-all?revision={revision}")
        .parse()
        .unwrap();
    let response = crate::admin::handlers::enable_overage_all(
        State(state),
        Query::try_from_uri(&uri).unwrap(),
    )
    .await
    .into_response();
    assert_eq!(response.status(), StatusCode::CONFLICT);
}

#[tokio::test]
async fn unknown_overage_is_skipped_with_confirmed_empty_preview() {
    let service = fixture(Box::new(|id| Box::pin(async move { row(id, 50.0) })));
    service.get_balance(1).await.unwrap();
    let preview = service.get_all_credentials().state_counts.unwrap();
    assert_eq!(preview.overage_enable_candidates, 0);
    let result = service
        .enable_overage_for_all_capable(&preview.overage_enable_revision)
        .await
        .unwrap();
    assert_eq!(result.skipped_ids, [1]);
    assert!(result.enabled_ids.is_empty());
    assert!(result.failed_ids.is_empty());
}

fn delayed_first() -> (AdminService, Arc<Notify>, Arc<AtomicUsize>) {
    let release = Arc::new(Notify::new());
    let calls = Arc::new(AtomicUsize::new(0));
    let service = fixture(Box::new({
        let release = release.clone();
        let calls = calls.clone();
        move |id| {
            let release = release.clone();
            let index = calls.fetch_add(1, Ordering::SeqCst);
            Box::pin(async move {
                if index == 0 {
                    release.notified().await;
                }
                row(id, if index == 0 { 10.0 } else { 70.0 })
            })
        }
    }));
    (service, release, calls)
}

#[tokio::test]
async fn balance_endpoint_preserves_cache_unless_refresh_is_explicit() {
    use crate::admin::middleware::AdminState;
    use axum::{
        body::to_bytes,
        extract::{Path, Query, State},
        response::IntoResponse,
    };

    let calls = Arc::new(AtomicUsize::new(0));
    let service = fixture(Box::new({
        let calls = calls.clone();
        move |id| {
            let call = calls.fetch_add(1, Ordering::SeqCst) + 1;
            Box::pin(async move { row(id, call as f64 * 10.0) })
        }
    }));

    let state = AdminState::new(
        "fixture-admin",
        service,
        Arc::new(crate::admin::client_keys::ClientKeyManager::new()),
        Arc::new(crate::admin::usage_stats::UsageAggregator::new()),
        Arc::new(crate::admin::trace_db::TraceStore::open_in_memory().unwrap()),
        Arc::new(crate::admin::groups::GroupManager::new()),
    );
    let mut previous = None;
    for (query, used) in [
        ("", 10.0),
        ("?refresh=false", 10.0),
        ("?refresh=1", 20.0),
        ("", 20.0),
        ("?refresh=true", 30.0),
        ("", 30.0),
    ] {
        let uri = format!("/api/admin/credentials/1/balance{query}")
            .parse()
            .unwrap();
        let response = crate::admin::handlers::get_credential_balance(
            State(state.clone()),
            Path(1),
            Query::try_from_uri(&uri).unwrap(),
        )
        .await
        .into_response();
        assert!(response.status().is_success());
        let body = to_bytes(response.into_body(), 64 * 1024).await.unwrap();
        let body: serde_json::Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(body["currentUsage"], used);
        let observed = body["observedAt"].as_f64().unwrap();
        if let Some((last_used, last_observed)) = previous
            && used == last_used
        {
            assert_eq!(observed, last_observed);
        }
        previous = Some((used, observed));
    }
    assert_eq!(calls.load(Ordering::SeqCst), 3);
}

#[tokio::test]
async fn concurrent_explicit_refreshes_share_one_upstream_request() {
    let (service, release, calls) = delayed_first();
    let first = service.get_balance_observation(1, true);
    tokio::pin!(first);
    assert!(futures::poll!(&mut first).is_pending());

    let second = service.get_balance_observation(1, true);
    tokio::pin!(second);
    assert!(futures::poll!(&mut second).is_pending());
    release.notify_one();

    let (first, second) = tokio::join!(first, second);
    let (data, observed_at) = first.unwrap();
    let (other, other_at) = second.unwrap();
    assert_eq!(data.current_usage, 10.0);
    assert_eq!(other.current_usage, 10.0);
    assert_eq!(other_at, observed_at);
    assert_eq!(calls.load(Ordering::SeqCst), 1);
}

#[tokio::test(start_paused = true)]
async fn manual_refresh_joins_scheduled_query_and_preserves_quota_confirmation() {
    let (service, release, calls) = delayed_first();
    service
        .token_manager
        .report_quota_exhausted_for_request(1, None, None);
    let mut scheduled = std::pin::pin!(service.refresh_all_balances());
    assert!(futures::poll!(&mut scheduled).is_pending());
    let mut manual = std::pin::pin!(service.get_balance_observation(1, true));
    assert!(futures::poll!(&mut manual).is_pending());
    release.notify_one();
    let (counts, response) = tokio::join!(scheduled, manual);
    assert_eq!(counts, (1, 0));
    assert_eq!(response.unwrap().0.current_usage, 10.0);
    // 同周期的确认快照应继续复用，不能因手动刷新又触发下一轮补采。
    assert_eq!(service.refresh_all_balances().await, (0, 0));
    assert_eq!(calls.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn failed_refresh_keeps_last_successful_balance() {
    let calls = Arc::new(AtomicUsize::new(0));
    let service = fixture(Box::new({
        let calls = calls.clone();
        move |id| {
            let call = calls.fetch_add(1, Ordering::SeqCst);
            Box::pin(async move {
                if call == 0 {
                    row(id, 25.0)
                } else {
                    Err(AdminServiceError::UpstreamError("test failure".into()))
                }
            })
        }
    }));

    let (_, collected) = service.get_balance_observation(1, false).await.unwrap();
    assert!(matches!(
        service.get_balance_observation(1, true).await,
        Err(AdminServiceError::UpstreamError(_))
    ));
    let (cached, observed) = service.get_balance_observation(1, false).await.unwrap();
    assert_eq!(cached.current_usage, 25.0);
    assert_eq!(observed, collected);
    assert_eq!(calls.load(Ordering::SeqCst), 2);
}

#[tokio::test]
async fn deleted_account_is_not_repopulated_by_late_balance() {
    let (mut service, release, _) = delayed_first();
    let path = std::env::temp_dir().join(format!("kiro-balance-{}.json", Uuid::new_v4()));
    service.cache_path = Some(path.clone());
    let mut request = std::pin::pin!(service.get_balance(1));
    assert!(futures::poll!(&mut request).is_pending());
    service.delete_credential(1).unwrap();
    release.notify_one();
    let result = request.await;
    let persisted = AdminService::load_balance_cache_from(&service.cache_path);
    std::fs::remove_file(path).unwrap();
    assert!(
        !persisted.contains_key(&1),
        "deleted account written back to disk"
    );
    assert!(matches!(result, Err(AdminServiceError::BalanceInvalidated)));
}

#[tokio::test(start_paused = true)]
async fn invalidated_background_balance_cannot_overwrite_a_new_observation() {
    let (service, release, _) = delayed_first();
    let mut scheduled = std::pin::pin!(service.refresh_all_balances());
    assert!(futures::poll!(&mut scheduled).is_pending());
    service.invalidate_balance_cache(1);
    assert_eq!(service.get_balance(1).await.unwrap().current_usage, 70.0);
    release.notify_one();
    scheduled.await;
    assert_eq!(service.get_balance(1).await.unwrap().current_usage, 70.0);
}

#[tokio::test]
async fn restart_preserves_fresh_balance_but_never_reuses_the_previous_cycle() {
    let path = Some(std::env::temp_dir().join(format!("kiro-restart-{}.json", Uuid::new_v4())));
    let mut before = fixture(Box::new(|id| Box::pin(async move { row(id, 100.0) })));
    before.cache_path = path.clone();
    before.get_balance(1).await.unwrap();
    let now = balance_timestamp();
    for (reset, expiry, stale) in [
        (now + 120.0, None, false),
        (now - 10.0, None, true),
        (now + 120.0, Some(now - 10.0), true),
    ] {
        {
            let mut cache = before.balance_cache.lock();
            let sample = cache.entries.get_mut(&1).unwrap();
            sample.cached_at = now - 30.0;
            sample.data.next_reset_at = Some(reset);
            sample.valid_until = expiry;
        }
        before.save_balance_cache();
        let after = fixture(Box::new(|id| Box::pin(async move { row(id, 0.0) })));
        after.balance_cache.lock().entries = AdminService::load_balance_cache_from(&path);
        std::fs::remove_file(path.as_ref().unwrap()).unwrap();
        let list = after.get_all_credentials();
        let cached = &list.credentials[0];
        assert_eq!(cached.balance.as_ref().unwrap().current_usage, 100.0);
        assert_eq!(cached.balance_stale, stale);
        assert_eq!(list.state_counts.unwrap().quota, usize::from(!stale));
        if stale {
            assert!(after.disable_quota_exceeded().disabled_ids.is_empty());
        }
        let balance = after.get_balance(1).await.unwrap();
        assert_eq!(balance.current_usage, if stale { 0.0 } else { 100.0 });
    }
}
