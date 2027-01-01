//! Model picker price ordering and row pricing.
//! Ported from `common/src/util/freebuff-price-order.ts`.

use std::cmp::Ordering;

use serde_json::Value;

fn price_of(info: &Value, key: &str, model_id: &str) -> Option<f64> {
    info.get(key)
        .and_then(|prices| prices.get(model_id))
        .and_then(Value::as_f64)
}

fn price_or_infinity(info: &Value, key: &str, model_id: &str) -> f64 {
    price_of(info, key, model_id).unwrap_or(f64::INFINITY)
}

fn order_of(x: f64, y: f64) -> Ordering {
    if x == y {
        Ordering::Equal
    } else if x < y {
        Ordering::Less
    } else {
        Ordering::Greater
    }
}

pub fn compare_by_freebucks_price(
    freebucks: &Value,
    a_id: &str,
    a_name: &str,
    b_id: &str,
    b_name: &str,
) -> Ordering {
    let price_a = price_or_infinity(freebucks, "prices", a_id);
    let price_b = price_or_infinity(freebucks, "prices", b_id);
    let list_a = price_of(freebucks, "listPrices", a_id)
        .or_else(|| price_of(freebucks, "prices", a_id))
        .unwrap_or(f64::INFINITY);
    let list_b = price_of(freebucks, "listPrices", b_id)
        .or_else(|| price_of(freebucks, "prices", b_id))
        .unwrap_or(f64::INFINITY);
    order_of(price_a, price_b)
        .then_with(|| order_of(list_a, list_b))
        .then_with(|| a_name.cmp(b_name))
}

pub fn freebucks_list_price_for(info: Option<&Value>, model_id: &str) -> Option<f64> {
    let info = info?;
    let price = price_of(info, "prices", model_id)?;
    let list_price = price_of(info, "listPrices", model_id)?;
    if list_price <= price {
        None
    } else {
        Some(list_price)
    }
}

pub fn freebucks_solo_discount_for(
    info: Option<&Value>,
    model_id: &str,
    section: Option<&str>,
) -> f64 {
    if section == Some("powerful") {
        return 0.0;
    }
    let Some(info) = info else {
        return 0.0;
    };
    if info
        .get("soloDiscountExcludedModelIds")
        .and_then(Value::as_array)
        .is_some_and(|ids| {
            ids.iter()
                .any(|id| id.as_str() == Some(model_id))
        })
    {
        return 0.0;
    }
    info.get("soloDiscount")
        .and_then(Value::as_f64)
        .unwrap_or(0.0)
}

pub fn freebucks_row_price(
    info: Option<&Value>,
    model_id: &str,
    quoted: Option<f64>,
    section: Option<&str>,
) -> (Option<f64>, Option<f64>) {
    let Some(quoted) = quoted else {
        return (None, None);
    };
    let price = (quoted - freebucks_solo_discount_for(info, model_id, section)).max(0.0);
    let list_price = freebucks_list_price_for(info, model_id)
        .or(if price < quoted { Some(quoted) } else { None });
    (Some(price), list_price)
}
