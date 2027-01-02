//! Partner brand palette validation.
//! Ported from `common/src/ads/partner-brand.ts`.

pub const PARTNER_BRANDS: &[&str] = &["greptile", "posthog"];

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PartnerBrandColors {
    pub background: String,
    pub ink: String,
}

#[derive(Debug, Clone, Default)]
pub struct PartnerBrandCreative {
    pub partner_brand: Option<String>,
    pub brand_color: Option<String>,
    pub brand_ink: Option<String>,
}

pub fn is_partner_brand(value: &str) -> bool {
    PARTNER_BRANDS.contains(&value)
}

/// `#rrggbb`, the only brand colour a partner creative may state.
pub fn is_valid_brand_hex(value: Option<&str>) -> bool {
    let Some(value) = value else {
        return false;
    };
    value.len() == 7
        && value.starts_with('#')
        && value[1..].chars().all(|ch| ch.is_ascii_hexdigit())
}

pub fn partner_brand_colors(ad: &PartnerBrandCreative) -> Option<PartnerBrandColors> {
    let brand = ad.partner_brand.as_deref()?;
    if !is_partner_brand(brand)
        || !is_valid_brand_hex(ad.brand_color.as_deref())
        || !is_valid_brand_hex(ad.brand_ink.as_deref())
    {
        return None;
    }
    Some(PartnerBrandColors {
        background: ad.brand_color.clone()?,
        ink: ad.brand_ink.clone()?,
    })
}

/// Existing Greptile treatments also apply outside the above-composer banner.
pub fn greptile_brand_colors(ad: &PartnerBrandCreative) -> Option<PartnerBrandColors> {
    if ad.partner_brand.as_deref() == Some("greptile") {
        partner_brand_colors(ad)
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn brand_colors_require_known_brand_and_valid_hex() {
        let ad = PartnerBrandCreative {
            partner_brand: Some("greptile".to_string()),
            brand_color: Some("#AABBCC".to_string()),
            brand_ink: Some("#ffffff".to_string()),
        };
        assert_eq!(
            greptile_brand_colors(&ad),
            Some(PartnerBrandColors {
                background: "#AABBCC".to_string(),
                ink: "#ffffff".to_string(),
            })
        );
        let bad = PartnerBrandCreative {
            partner_brand: Some("posthog".to_string()),
            brand_color: Some("#abc".to_string()),
            brand_ink: Some("#ffffff".to_string()),
        };
        assert_eq!(partner_brand_colors(&bad), None);
        assert_eq!(greptile_brand_colors(&bad), None);
        assert!(!is_valid_brand_hex(Some("#gggggg")));
    }
}
