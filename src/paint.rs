/// 与 UI 框架无关的颜色值（纯 std），用于设置状态层，替代 egui 的 Color32。
///
/// 只为表达 sRGB 的 r/g/b 三个通道；alpha 不需要（主题色、壁纸色、语义色都是不透明色），
/// 需要透明语义时用 [Rgb::transparent]。绘制层按各自框架转换成 Color32 / Hsla。
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub struct Rgb {
    pub r: u8,
    pub g: u8,
    pub b: u8,
}

impl Rgb {
    pub const fn from_rgb(r: u8, g: u8, b: u8) -> Self {
        Self { r, g, b }
    }

    /// 解析 #rgb / #rrggbb / rrggbb / rrggbbaa（末尾两个十六进制数字为 alpha，忽略）。
    pub fn from_hex(raw: &str) -> Option<Self> {
        let hex = raw.trim().trim_start_matches('#');
        let digits: Vec<u8> = hex
            .chars()
            .map(|c| c.to_digit(16).map(|v| v as u8))
            .collect::<Option<Vec<u8>>>()?;
        let (r, g, b) = match digits.len() {
            3 => (digits[0] * 17, digits[1] * 17, digits[2] * 17),
            6 => (
                digits[0] * 16 + digits[1],
                digits[2] * 16 + digits[3],
                digits[4] * 16 + digits[5],
            ),
            8 => (
                digits[0] * 16 + digits[1],
                digits[2] * 16 + digits[3],
                digits[4] * 16 + digits[5],
            ),
            _ => return None,
        };
        Some(Self { r, g, b })
    }

    /// #rrggbb（与磁盘 JSON 格式一致）。
    pub fn to_hex(&self) -> String {
        format!("#{:02x}{:02x}{:02x}", self.r, self.g, self.b)
    }

    /// 0x00rrggbb。
    pub fn to_u32(&self) -> u32 {
        ((self.r as u32) << 16) | ((self.g as u32) << 8) | self.b as u32
    }

    /// 透明色（r=g=b=0），供「无颜色」语义用（如壁纸 Default）。
    pub const fn transparent() -> Self {
        Self { r: 0, g: 0, b: 0 }
    }
}

#[cfg(test)]
mod tests {
    use super::Rgb;

    #[test]
    fn hex_roundtrip() {
        let c = Rgb::from_rgb(0x2a, 0xab, 0xee);
        assert_eq!(c.to_hex(), "#2aabee");
        assert_eq!(c.to_u32(), 0x2a_ab_ee);
        assert_eq!(Rgb::from_hex("#2aabee"), Some(c));
        assert_eq!(Rgb::from_hex("2AABEE"), Some(c));
        assert_eq!(Rgb::from_hex("#abc"), Some(Rgb::from_rgb(0xaa, 0xbb, 0xcc)));
        assert_eq!(Rgb::from_hex("#2aabee80"), Some(c));
        assert_eq!(Rgb::from_hex("nope"), None);
        assert_eq!(Rgb::from_hex("#12345"), None);
        assert_eq!(Rgb::transparent(), Rgb::from_rgb(0, 0, 0));
    }
}
