use super::{PreviewError, abi};

/// Presentation hints validated on the preview worker. Colors are opaque RGB.
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DocumentStyle {
    version: u8,
    pub background: Option<[u8; 3]>,
    pub foreground: Option<[u8; 3]>,
    pub code: Option<[u8; 3]>,
    pub link: Option<[u8; 3]>,
    pub strong: Option<[u8; 3]>,
    pub quote: Option<[u8; 3]>,
    pub divider: Option<[u8; 3]>,
    pub destination: Option<[u8; 3]>,
    pub heading_colors: Option<[[u8; 3]; 6]>,
    pub heading_percent: Option<[u8; 6]>,
    pub monospace: Option<bool>,
    pub font_size: Option<u8>,
    pub margins: Option<[u8; 2]>,
    pub shade_code: Option<bool>,
    pub space_lists: Option<bool>,
}

impl DocumentStyle {
    /// Decode the versioned presentation record. Unspecified fields inherit
    /// the host theme. Invalid values reject the snapshot before UI layout.
    pub fn parse(json: &str) -> Result<Self, PreviewError> {
        if json.len() > abi::MAX_PRESENTATION_BYTES {
            return Err(PreviewError::Limit);
        }
        let style: Self = serde_json::from_str(json).map_err(|_| PreviewError::InvalidOutput)?;
        if style.version != 1
            || style.margins.is_some_and(|m| m.into_iter().any(|v| v > 48))
            || style.font_size.is_some_and(|v| !(8..=32).contains(&v))
            || style
                .heading_percent
                .is_some_and(|sizes| sizes.into_iter().any(|v| !(75..=200).contains(&v)))
        {
            return Err(PreviewError::InvalidOutput);
        }
        Ok(style)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validates_version_dimensions_colors_and_size() {
        let style = DocumentStyle::parse(r#"{"version":1,"background":[30,40,50]}"#).unwrap();
        assert_eq!(style.background, Some([30, 40, 50]));
        assert_eq!(style.font_size, None);
        for invalid in [
            r#"{}"#,
            r#"{"version":2}"#,
            r#"{"version":1,"font_size":0}"#,
            r#"{"version":1,"background":[256,0,0]}"#,
            r#"{"version":1,"margins":[0,49]}"#,
            r#"{"version":1,"heading_percent":[100,100,100,100,100,201]}"#,
        ] {
            assert_eq!(
                DocumentStyle::parse(invalid),
                Err(PreviewError::InvalidOutput)
            );
        }
        assert_eq!(
            DocumentStyle::parse(&" ".repeat(2049)),
            Err(PreviewError::Limit)
        );
    }
}
