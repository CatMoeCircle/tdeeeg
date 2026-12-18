//! 老虎机骰子的三卷轴合并：

use serde_json::Value;

use crate::{decode, AnimError, Result};

/// 将中、右卷轴并入左卷轴，给资源 id 与图层 refId 加卷轴名前缀。
/// 输入是 TGS 或原始 Lottie JSON，输出是可再次交给 AnimSource::load 的 JSON。
pub fn merge_reels(left: &[u8], center: &[u8], right: &[u8]) -> Result<Vec<u8>> {
    let (left_json, _) = decode::from_bytes(left)?;
    let (center_json, _) = decode::from_bytes(center)?;
    let (right_json, _) = decode::from_bytes(right)?;
    let mut left: Value =
        serde_json::from_slice(&left_json).map_err(|error| AnimError::Parse(error.to_string()))?;
    let center: Value = serde_json::from_slice(&center_json)
        .map_err(|error| AnimError::Parse(error.to_string()))?;
    let right: Value =
        serde_json::from_slice(&right_json).map_err(|error| AnimError::Parse(error.to_string()))?;
    if !left.get("assets").is_some_and(Value::is_array)
        || !left.get("layers").is_some_and(Value::is_array)
    {
        return Err(AnimError::Parse("左卷轴缺少 assets 或 layers".into()));
    }

    for (fallback, part) in [("center", &center), ("right", &right)] {
        let name = part
            .get("nm")
            .and_then(Value::as_str)
            .filter(|name| !name.is_empty())
            .unwrap_or(fallback);
        let part_assets = part
            .get("assets")
            .and_then(Value::as_array)
            .ok_or_else(|| AnimError::Parse(format!("{name} 卷轴缺少 assets")))?;
        let part_layers = part
            .get("layers")
            .and_then(Value::as_array)
            .ok_or_else(|| AnimError::Parse(format!("{name} 卷轴缺少 layers")))?;

        for asset in part_assets {
            let mut asset = asset.clone();
            prefix_asset(&mut asset, name)?;
            prefix_asset_references(&mut asset, name);
            left["assets"].as_array_mut().unwrap().push(asset);
        }
        for layer in part_layers {
            let mut layer = layer.clone();
            prefix_references(&mut layer, name);
            left["layers"].as_array_mut().unwrap().push(layer);
        }
    }

    serde_json::to_vec(&left).map_err(|error| AnimError::Parse(error.to_string()))
}

fn prefix_asset(asset: &mut Value, name: &str) -> Result<()> {
    if let Some(id) = asset.get_mut("id") {
        let prefixed = match id {
            Value::String(id) => Value::String(format!("{name}_{id}")),
            Value::Number(id) => Value::String(format!("{name}_{id}")),
            _ => return Err(AnimError::Parse("卷轴资源 id 不是字符串或数字".into())),
        };
        *id = prefixed;
    }
    Ok(())
}

fn prefix_asset_references(asset: &mut Value, name: &str) {
    prefix_references(asset, name);
    if let Some(nested) = asset.get_mut("layers").and_then(Value::as_array_mut) {
        for layer in nested {
            prefix_references(layer, name);
        }
    }
}

fn prefix_references(layer: &mut Value, name: &str) {
    let prefixed = layer
        .get("refId")
        .and_then(Value::as_str)
        .map(|reference| format!("{name}_{reference}"));
    if let Some(prefixed) = prefixed {
        layer["refId"] = Value::String(prefixed);
    }
    if let Some(nested) = layer.get_mut("layers").and_then(Value::as_array_mut) {
        for layer in nested {
            prefix_references(layer, name);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn merges_reels_without_asset_id_collisions() {
        let left = json!({
            "nm": "left", "assets": [{"id": "image_1", "layers": [{"refId": "image_1"}]}],
            "layers": [{"refId": "image_1", "layers": [{"refId": "image_1"}]}]
        });
        let center = json!({
            "nm": "middle", "assets": [{"id": "image_1"}],
            "layers": [{"refId": "image_1"}]
        });
        let right = json!({
            "nm": "last", "assets": [{"id": 1}], "layers": [{"refId": 1}]
        });
        let merged: Value = serde_json::from_slice(
            &merge_reels(
                serde_json::to_vec(&left).unwrap().as_slice(),
                serde_json::to_vec(&center).unwrap().as_slice(),
                serde_json::to_vec(&right).unwrap().as_slice(),
            )
            .unwrap(),
        )
        .unwrap();
        assert_eq!(merged["assets"].as_array().unwrap().len(), 3);
        assert_eq!(merged["layers"].as_array().unwrap().len(), 3);
        assert_eq!(merged["assets"][0]["layers"][0]["refId"], "image_1");
        assert_eq!(merged["layers"][0]["layers"][0]["refId"], "image_1");
        assert_eq!(merged["assets"][2]["id"], "last_1");
    }

    #[test]
    fn rejects_documents_without_layers() {
        let invalid = serde_json::to_vec(&json!({"assets": []})).unwrap();
        assert!(merge_reels(&invalid, &invalid, &invalid).is_err());
    }
}
