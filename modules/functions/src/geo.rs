//! Distances on the earth and float32 vectors as text.

use data_encoding::BASE64;
use rhai::{Dynamic, Engine, FLOAT};

use crate::{Result, error};

/// Mean earth radius in km, the common choice for the haversine formula.
const EARTH_RADIUS_KM: FLOAT = 6371.0;

pub(crate) fn register(engine: &mut Engine) {
    engine
        .register_fn(
            "haversine_km",
            |lat1: Dynamic, lon1: Dynamic, lat2: Dynamic, lon2: Dynamic| -> Result<FLOAT> {
                let [lat1, lon1, lat2, lon2] = [lat1, lon1, lat2, lon2]
                    .map(|v| number(&v).ok_or_else(|| error("haversine_km", "expects numbers")));
                Ok(haversine_km(lat1?, lon1?, lat2?, lon2?))
            },
        )
        .register_fn("pack_f32_le_b64", |values: Dynamic| {
            pack_f32_le_b64(&values)
        });
}

fn haversine_km(lat1: FLOAT, lon1: FLOAT, lat2: FLOAT, lon2: FLOAT) -> FLOAT {
    let (phi1, phi2) = (lat1.to_radians(), lat2.to_radians());
    let half_dphi = (phi2 - phi1) / 2.0;
    let half_dlambda = (lon2 - lon1).to_radians() / 2.0;
    let a = half_dphi.sin().powi(2) + phi1.cos() * phi2.cos() * half_dlambda.sin().powi(2);
    // Rounding can push `a` just above 1 for antipodal points.
    2.0 * EARTH_RADIUS_KM * a.sqrt().min(1.0).asin()
}

#[allow(clippy::cast_possible_truncation)]
fn pack_f32_le_b64(values: &Dynamic) -> Result<String> {
    let name = "pack_f32_le_b64";
    let values = decyra_sdk::as_array(values).ok_or_else(|| {
        error(
            name,
            format!("expects an array, not {}", values.type_name()),
        )
    })?;
    let mut bytes = Vec::with_capacity(values.len() * 4);
    for (i, value) in values.iter().enumerate() {
        let x = number(value).ok_or_else(|| error(name, format!("element {i} is not a number")))?;
        bytes.extend_from_slice(&(x as f32).to_le_bytes());
    }
    Ok(BASE64.encode(&bytes))
}

/// An integer or float as a float.
#[allow(clippy::cast_precision_loss)]
fn number(value: &Dynamic) -> Option<FLOAT> {
    value
        .as_float()
        .ok()
        .or_else(|| value.as_int().ok().map(|i| i as FLOAT))
}
