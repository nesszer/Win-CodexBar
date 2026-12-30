//! Lenient lookups over the expanded Qwen Cloud console JSON.

use serde_json::Value;

pub(super) use crate::providers::alibabatokenplan::fields::{
    USED_QUOTA_KEYS, date_field, deep_find, expand_json_strings, find_first_array, find_first_date,
    find_first_i64, find_first_object, find_first_string, find_first_value_for_key,
    find_object_containing_any_of, first_date, first_string, parse_bool, percentage_points,
};

pub(super) fn number_field(value: &Value, key: &str) -> Option<f64> {
    value.as_object().and_then(|map| parse_f64(map.get(key)))
}

pub(super) const PLAN_NAME_KEYS: &[&str] = &[
    "planName",
    "plan_name",
    "packageName",
    "package_name",
    "commodityName",
    "commodity_name",
    "instanceName",
    "instance_name",
    "displayName",
    "display_name",
    "name",
    "title",
    "planType",
    "plan_type",
    "ProductName",
    "productName",
    "InstanceCode",
];

pub(super) const TOTAL_QUOTA_KEYS: &[&str] = &[
    "totalQuota",
    "total_quota",
    "totalCredits",
    "totalCredit",
    "quota",
    "creditLimit",
    "creditsTotal",
    "monthlyTotalQuota",
    "amount",
    "totalValue",
    "TotalValue",
    "CycleTotalValue",
    "cycleTotalValue",
    "subscriptionTotalNumber",
    "SubscriptionTotalNumber",
];

pub(super) const REMAINING_QUOTA_KEYS: &[&str] = &[
    "remainingQuota",
    "remainQuota",
    "remainingCredits",
    "remainingCredit",
    "availableCredits",
    "balance",
    "remaining",
    "availableAmount",
    "remainAmount",
    "totalSurplusValue",
    "TotalSurplusValue",
    "surplusValue",
    "SurplusValue",
    "CycleSurplusValue",
    "cycleSurplusValue",
];

pub(super) const RESET_DATE_KEYS: &[&str] = &[
    "nextRefreshTime",
    "resetTime",
    "periodEndTime",
    "billingCycleEnd",
    "billCycleEndTime",
    "expireTime",
    "expirationTime",
    "endTime",
    "EndTime",
    "validEndTime",
    "instanceEndTime",
    "nearestExpireDate",
    "NearestExpireDate",
];

pub(super) fn find_token_plan_instance(value: &Value) -> Option<Value> {
    find_first_object(
        value,
        &[
            "tokenPlanInstanceInfo",
            "token_plan_instance_info",
            "instanceInfo",
            "instance_info",
        ],
    )
    .or_else(|| {
        find_first_array(
            value,
            &[
                "tokenPlanInstanceInfos",
                "token_plan_instance_infos",
                "instanceInfos",
                "instances",
                "EquityList",
                "Data",
                "data",
                "successResponse",
            ],
        )
        .and_then(|values| {
            values
                .into_iter()
                .filter(Value::is_object)
                .max_by_key(active_signal_score)
        })
    })
}

pub(super) fn find_quota_info(value: &Value) -> Option<Value> {
    find_first_object(
        value,
        &[
            "quotaInfo",
            "quota_info",
            "tokenPlanQuotaInfo",
            "token_plan_quota_info",
        ],
    )
    .or_else(|| {
        find_first_array(value, &["EquityList", "equityList"]).and_then(|values| {
            values.into_iter().find(|item| {
                item.as_object().is_some_and(|map| {
                    map.contains_key("CycleTotalValue")
                        || map.contains_key("cycleTotalValue")
                        || map.contains_key("CycleSurplusValue")
                })
            })
        })
    })
    .or_else(|| {
        let keys: Vec<&str> = USED_QUOTA_KEYS
            .iter()
            .chain(TOTAL_QUOTA_KEYS.iter())
            .chain(REMAINING_QUOTA_KEYS.iter())
            .copied()
            .collect();
        find_object_containing_any_of(value, &keys)
    })
}

pub(super) fn first_f64(value: &Value, keys: &[&str]) -> Option<f64> {
    value
        .as_object()
        .and_then(|map| keys.iter().find_map(|key| parse_f64(map.get(*key))))
}

pub(super) fn find_first_f64(value: &Value, keys: &[&str]) -> Option<f64> {
    deep_find(value, &|node| first_f64(node, keys))
}

pub(super) fn find_first_bool(value: &Value, keys: &[&str]) -> Option<bool> {
    deep_find(value, &|node| {
        let map = node.as_object()?;
        keys.iter().find_map(|key| parse_bool(map.get(*key)))
    })
}

fn parse_f64(value: Option<&Value>) -> Option<f64> {
    match value? {
        Value::Number(number) => number.as_f64(),
        Value::String(text) => text.trim().replace(',', "").parse().ok(),
        _ => None,
    }
    .filter(|v| v.is_finite())
}

fn active_signal_score(value: &Value) -> i32 {
    let status = first_string(value, &["status", "instanceStatus", "state", "Status"])
        .unwrap_or_default()
        .to_uppercase();
    if ["VALID", "ACTIVE", "NORMAL"].contains(&status.as_str()) {
        return 3;
    }
    if [
        "EXPIRED",
        "INVALID",
        "INACTIVE",
        "DISABLED",
        "TERMINATED",
        "STOPPED",
    ]
    .contains(&status.as_str())
    {
        return -1;
    }
    parse_bool(
        value
            .as_object()
            .and_then(|map| map.get("isActive").or_else(|| map.get("active"))),
    )
    .map(|active| if active { 3 } else { -1 })
    .unwrap_or(0)
}
