//! 通用 Win32 辅助函数。

/// 转成以 NUL 结尾的 UTF-16，供 Win32 `PCWSTR` 参数使用。
pub fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(std::iter::once(0)).collect()
}

/// 把文本写入定长 UTF-16 数组（如 `NOTIFYICONDATAW::szTip`），截断并补零。
pub fn fill_fixed(dst: &mut [u16], text: &str) {
    if dst.is_empty() {
        return;
    }
    let mut count = 0;
    for unit in text.encode_utf16() {
        if count >= dst.len() - 1 {
            break;
        }
        dst[count] = unit;
        count += 1;
    }
    dst[count..].fill(0);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wide_terminates_with_nul() {
        let wide = wide("气泡");
        assert_eq!(wide.last(), Some(&0));
        assert_eq!(wide[0], '气' as u16);
        assert_eq!(wide.len(), 3);
    }

    #[test]
    fn fill_fixed_truncates_and_terminates() {
        let mut buffer = [1u16; 8];
        fill_fixed(&mut buffer, "abcdefghij");
        assert_eq!(&buffer[..8], &[97, 98, 99, 100, 101, 102, 103, 0]);
    }

    #[test]
    fn fill_fixed_zeroes_rest_of_buffer_for_short_text() {
        let mut buffer = [1u16; 6];
        fill_fixed(&mut buffer, "abc");
        assert_eq!(&buffer[..], &[97, 98, 99, 0, 0, 0]);
    }
}
