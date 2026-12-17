//! Exercise the production request loops with in-memory HTTP responses only.
use super::*;
use crate::admin::types::BalanceResponse;
use serde_json::json;
use std::future::ready;

fn response(status: u16, body: serde_json::Value) -> reqwest::Result<reqwest::Response> {
    Ok(http::Response::builder()
        .status(status)
        .header("retry-after", "12")
        .body(body.to_string())
        .unwrap()
        .into())
}

fn builder_id() -> KiroCredentials {
    KiroCredentials {
        auth_method: Some("idc".into()),
        provider: Some("BuilderId".into()),
        profile_arn: Some(BUILDER_ID_PROFILE_ARN.into()),
        ..Default::default()
    }
}

fn credit_only_usage() -> serde_json::Value {
    json!({
        "usageBreakdownList": [{
            "resourceType": "CREDIT",
            "currentUsageWithPrecision": 25.21,
            "usageLimitWithPrecision": 5000.0,
            "unit": "CREDITS"
        }],
        "overageConfiguration": {"overageStatus": "DISABLED"},
        "nextDateReset": 12345
    })
}

// 只构造请求，不访问网络，也不要求 macOS 系统代理服务可用。
fn offline_client() -> reqwest::Client {
    reqwest::Client::builder().no_proxy().build().unwrap()
}

#[tokio::test]
async fn builder_balance_uses_own_region_and_reports_credit_only_usage() {
    let client = offline_client();
    for stored in [None, Some(BUILDER_ID_PROFILE_ARN.to_owned())] {
        let account = KiroCredentials {
            auth_region: Some("eu-west-1".into()),
            profile_arn: stored.clone(),
            ..builder_id()
        };
        let mut calls = 0;
        let usage = fetch_usage_limits(
            &account,
            &Config::default(),
            ApiDomain::Kiro,
            "fixture",
            &client,
            |builder| {
                calls += 1;
                let req = builder.build().unwrap();
                assert_eq!(req.method(), reqwest::Method::POST);
                assert_eq!(
                    req.url().host_str(),
                    Some("management.eu-central-1.kiro.dev")
                );
                assert_eq!(req.url().path(), "/");
                assert_eq!(
                    req.headers()["x-amz-target"],
                    "AmazonCodeWhispererService.GetUsageLimits"
                );
                assert_eq!(req.headers()["content-type"], "application/x-amz-json-1.0");
                let params: HashMap<_, _> = req.url().query_pairs().collect();
                assert_eq!(params["profileArn"], BUILDER_ID_PROFILE_ARN);
                assert_eq!(params["origin"], "AI_EDITOR");
                assert_eq!(params["isEmailRequired"], "true");
                let body: serde_json::Value =
                    serde_json::from_slice(req.body().unwrap().as_bytes().unwrap()).unwrap();
                assert_eq!(body["profileArn"], BUILDER_ID_PROFILE_ARN);
                assert_eq!(body["origin"], "AI_EDITOR");
                assert_eq!(body["isEmailRequired"], true);
                ready(response(200, credit_only_usage()))
            },
        )
        .await
        .unwrap();
        assert_eq!(calls, 1);
        assert_eq!(account.profile_arn, stored);
        let b = BalanceResponse::from_usage(7, &usage, 1000.0).unwrap();
        assert_eq!((b.id, b.current_usage, b.usage_limit), (7, 25.21, 5000.0));
        assert!((b.remaining - 4974.79).abs() < 1e-8);
        assert!((b.usage_percentage - 0.5042).abs() < 1e-8);
        assert_eq!(b.next_reset_at, Some(12345.0));
        assert_eq!(b.overage_enabled, Some(false));
    }
}

#[tokio::test]
async fn builder_balance_distinguishes_unknown_zero_and_overage() {
    let client = offline_client();
    for (payload, expected) in [
        (json!({"nextDateReset":12345}), None),
        (json!({"usageBreakdownList": null}), None),
        (
            json!({"usageBreakdownList":[{"resourceType":"CREDIT","usageLimit":100}]}),
            None,
        ),
        (
            json!({"usageBreakdownList":[{"resourceType":"CREDIT","usageLimit":100,"currentUsage":0}]}),
            Some((100.0, 0.0)),
        ),
        (
            json!({"usageBreakdownList":[{"resourceType":"CREDIT","usageLimit":100,"currentUsage":125}]}),
            Some((-25.0, 125.0)),
        ),
    ] {
        let usage = fetch_usage_limits(
            &builder_id(),
            &Config::default(),
            ApiDomain::Kiro,
            "fixture",
            &client,
            |_| ready(response(200, payload.clone())),
        )
        .await
        .unwrap();
        assert_eq!(
            BalanceResponse::from_usage(7, &usage, 1000.0)
                .map(|b| (b.remaining, b.usage_percentage)),
            expected
        );
    }
}

#[tokio::test]
async fn builder_balance_does_not_retry_denials_or_convert_failures_to_zero() {
    let client = offline_client();
    for status in [400, 401, 403, 429, 503] {
        let mut calls = 0;
        let error = fetch_usage_limits(
            &builder_id(),
            &Config::default(),
            ApiDomain::Kiro,
            "fixture",
            &client,
            |_| {
                calls += 1;
                ready(response(
                    status,
                    json!({"message":"Invalid profileArn.","detail":"private"}),
                ))
            },
        )
        .await
        .unwrap_err();
        assert_eq!(calls, 1);
        assert_eq!(error.is::<BuilderBalanceProfileRejected>(), status == 400);
        assert_eq!(error.is::<UpstreamRateLimitError>(), status == 429);
        assert!(!error.to_string().contains("private"));
    }
}

#[tokio::test]
async fn builder_balance_can_fall_back_when_protocol_is_not_supported() {
    let client = offline_client();
    for status in [404, 405, 415] {
        let mut calls = 0;
        let usage = fetch_usage_limits(
            &builder_id(),
            &Config::default(),
            ApiDomain::Kiro,
            "fixture",
            &client,
            |builder| {
                calls += 1;
                let req = builder.build().unwrap();
                assert_eq!(req.url().host_str(), Some("management.us-east-1.kiro.dev"));
                if calls == 1 {
                    assert_eq!(req.method(), reqwest::Method::POST);
                    return ready(response(status, json!({})));
                }
                assert_eq!(req.method(), reqwest::Method::GET);
                assert_eq!(req.url().path(), "/getUsageLimits");
                ready(response(200, credit_only_usage()))
            },
        )
        .await
        .unwrap();
        assert_eq!(calls, 2);
        assert_eq!(usage.credit_totals_at(1000.0), Some((25.21, 5000.0)));
    }
}

#[tokio::test]
async fn balance_other_identities_and_legacy_domain_keep_their_rest_contract() {
    let client = offline_client();
    for (domain, account) in [
        (ApiDomain::Amazonaws, builder_id()),
        (
            ApiDomain::Kiro,
            KiroCredentials {
                provider: None,
                ..builder_id()
            },
        ),
        (
            ApiDomain::Kiro,
            KiroCredentials {
                provider: Some("Enterprise".into()),
                ..builder_id()
            },
        ),
        (
            ApiDomain::Kiro,
            KiroCredentials {
                profile_arn: Some("real".into()),
                ..builder_id()
            },
        ),
        (
            ApiDomain::Kiro,
            KiroCredentials {
                auth_method: Some("api_key".into()),
                ..builder_id()
            },
        ),
        (
            ApiDomain::Kiro,
            KiroCredentials {
                auth_method: Some("external_idp".into()),
                ..builder_id()
            },
        ),
        (
            ApiDomain::Kiro,
            KiroCredentials {
                auth_method: Some("social".into()),
                provider: Some("Github".into()),
                profile_arn: Some("social".into()),
                ..Default::default()
            },
        ),
    ] {
        let result = fetch_usage_limits(
            &account,
            &Config::default(),
            domain,
            "fixture",
            &client,
            |builder| {
                let req = builder.build().unwrap();
                assert_eq!(req.method(), reqwest::Method::GET);
                assert_eq!(req.url().path(), "/getUsageLimits");
                assert_eq!(
                    req.url().host_str(),
                    Some(domain.management_host("us-east-1").as_str())
                );
                let params: HashMap<_, _> = req.url().query_pairs().collect();
                assert_eq!(
                    params.get("profileArn").map(|v| v.as_ref()),
                    account.effective_profile_arn()
                );
                ready(response(200, credit_only_usage()))
            },
        )
        .await
        .unwrap();
        assert_eq!(result.credit_totals_at(1000.0), Some((25.21, 5000.0)));
    }
}

#[tokio::test]
async fn rest_balance_only_retries_explicit_profile_errors_once_on_the_same_region() {
    for (status, message, expected_calls) in [
        (200, "", 1),
        (400, "Invalid profileArn.", 2),
        (400, "profileArn is required for this request.", 2),
        (400, "Improperly formed request.", 1),
        (400, "not authorized to access this feature", 1),
        (401, "Invalid profileArn.", 1),
        (429, "Invalid profileArn.", 1),
        (503, "Invalid profileArn.", 1),
    ] {
        let mut calls = 0;
        let result = query_usage_limits(
            &builder_id(),
            &["us-east-1", "eu-central-1"],
            "fixture",
            |region, profile, _| {
                calls += 1;
                assert_eq!(region, "us-east-1");
                assert_eq!(profile, (calls == 2).then_some(BUILDER_ID_PROFILE_ARN));
                if calls == 1 && status != 200 {
                    return ready(response(status, json!({"message": message})));
                }
                ready(response(200, credit_only_usage()))
            },
        )
        .await;
        assert_eq!(calls, expected_calls);
        if expected_calls == 2 || status == 200 {
            assert_eq!(
                result.unwrap().credit_totals_at(1000.0),
                Some((25.21, 5000.0))
            );
        } else {
            assert!(result.is_err());
        }
    }
}

#[tokio::test]
async fn balance_does_not_loop_or_substitute_an_unrelated_profile() {
    let mut legacy = builder_id();
    legacy.provider = None;
    let mut conflicting_method = builder_id();
    conflicting_method.auth_method = Some("social".into());
    let mut identified_by_url = legacy.clone();
    identified_by_url.start_url = Some(crate::kiro::auth::idc::BUILDER_ID_START_URL.into());
    let mut enterprise = legacy.clone();
    enterprise.provider = Some("Enterprise".into());
    let mut conflicting = builder_id();
    conflicting.start_url = Some("https://example.test/start".into());
    let mut real = builder_id();
    real.profile_arn = Some("arn:example:real".into());
    let mut key = builder_id();
    key.auth_method = Some("api_key".into());
    for (account, expected) in [
        (identified_by_url, vec![None, Some(BUILDER_ID_PROFILE_ARN)]),
        (legacy, vec![None]),
        (conflicting_method, vec![None]),
        (enterprise, vec![None]),
        (conflicting, vec![None]),
        (real, vec![Some("arn:example:real"), None]),
        (key, vec![None]),
        (KiroCredentials::default(), vec![None]),
    ] {
        let mut seen = vec![];
        let result = query_usage_limits(
            &account,
            &["us-east-1", "eu-central-1"],
            "fixture",
            |_, arn, _| {
                seen.push(arn.map(str::to_owned));
                assert!(seen.len() <= 2);
                ready(response(400, json!({"message":"Invalid profileArn."})))
            },
        )
        .await;
        assert!(result.is_err());
        assert_eq!(
            seen.iter().map(|s| s.as_deref()).collect::<Vec<_>>(),
            expected
        );
    }
}

#[tokio::test]
async fn version_retry_keeps_the_pending_balance_request_and_does_not_restart_the_loop() {
    let mut seen = Vec::new();
    let result = query_usage_limits(
        &builder_id(),
        &["us-east-1", "eu-central-1"],
        "new-version",
        |region, profile, version| {
            assert_eq!(region, "us-east-1");
            seen.push((profile.is_some(), version.to_owned()));
            ready(match seen.len() {
                1 | 3 => response(
                    400,
                    json!({"message":"Invalid profileArn.","detail":"private"}),
                ),
                2 => response(403, json!({"reason":"FEATURE_NOT_SUPPORTED"})),
                _ => panic!("unbounded retry"),
            })
        },
    )
    .await;
    assert_eq!(
        seen,
        [
            (false, USAGE_API_KIRO_VERSION.to_owned()),
            (true, USAGE_API_KIRO_VERSION.to_owned()),
            (true, "new-version".to_owned()),
        ]
    );
    let error = result.unwrap_err();
    assert!(error.is::<BuilderBalanceProfileRejected>());
    assert!(!error.to_string().contains("private"));
}

#[tokio::test]
async fn real_profile_keeps_original_version_fallback_order() {
    let account = KiroCredentials {
        profile_arn: Some("real".into()),
        provider: Some("Enterprise".into()),
        ..Default::default()
    };
    let mut calls = 0;
    let result = query_usage_limits(
        &account,
        &["us-east-1", "eu-central-1"],
        "new-version",
        |region, profile, version| {
            calls += 1;
            assert_eq!(region, "us-east-1");
            match calls {
                1 => {
                    assert_eq!((profile, version), (Some("real"), USAGE_API_KIRO_VERSION));
                    ready(response(400, json!({"message":"Invalid profileArn."})))
                }
                2 => {
                    assert_eq!((profile, version), (None, USAGE_API_KIRO_VERSION));
                    ready(response(403, json!({"reason":"FEATURE_NOT_SUPPORTED"})))
                }
                3 => {
                    assert_eq!((profile, version), (Some("real"), "new-version"));
                    ready(response(200, json!({"nextDateReset": 10})))
                }
                _ => panic!("unexpected retry"),
            }
        },
    )
    .await;
    assert_eq!(result.unwrap().next_date_reset, Some(10.0));
}

#[test]
fn auto_filled_placeholder_is_not_balance_identity_evidence() {
    let mut account = KiroCredentials {
        auth_method: Some("idc".into()),
        ..Default::default()
    };
    assert!(account.fill_default_profile_arn());
    assert!(!uses_builder_balance_profile(&account));
    let mut conflict = builder_id();
    conflict.auth_method = Some("social".into());
    assert!(!uses_builder_balance_profile(&conflict));
}
