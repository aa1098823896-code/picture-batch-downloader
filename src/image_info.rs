/// Read an unrotated JPEG's dimensions without decoding its pixels.
/// Indeterminate headers use the browser decoder, including EXIF orientation.
pub fn jpeg_size(mut bytes: &[u8]) -> Option<[u32; 2]> {
    bytes = bytes.strip_prefix(&[0xff, 0xd8])?;
    let mut size = None;
    while let Some(rest) = bytes.strip_prefix(&[0xff]) {
        let marker = rest.iter().position(|value| *value != 0xff)?;
        let (&kind, rest) = rest.get(marker..)?.split_first()?;
        let length = u16::from_be_bytes(rest.get(..2)?.try_into().ok()?) as usize;
        let payload = rest.get(2..length)?;
        match kind {
            0xe1 if payload.starts_with(b"Exif\0\0") => return None,
            0xc0..=0xcf if !matches!(kind, 0xc4 | 0xc8 | 0xcc) => {
                let height = u16::from_be_bytes(payload.get(1..3)?.try_into().ok()?);
                let width = u16::from_be_bytes(payload.get(3..5)?.try_into().ok()?);
                if width == 0 || height == 0 || size.is_some() {
                    return None;
                }
                size = Some([u32::from(width), u32::from(height)]);
            }
            0xda => return size,
            0xd8 | 0xd9 | 0x00 => return None,
            _ => {}
        }
        bytes = rest.get(length..)?;
    }
    None
}

#[cfg(test)]
mod tests {
    use super::jpeg_size;

    #[test]
    fn checks_jpeg_bounds_and_defers_orientation_to_the_decoder() {
        let frame = [0xff,0xc0,0,7,8,0x05,0xa0,0x03,0x20];
        let image = [[0xff,0xd8].as_slice(), &frame, &[0xff,0xda,0,2]].concat();
        assert_eq!(jpeg_size(&image), Some([800, 1440]));
        assert_eq!(jpeg_size(&image[..image.len()-1]), None);
        let oriented = [[0xff,0xd8].as_slice(), &frame, b"\xff\xe1\x00\x08Exif\0\0", &[0xff,0xda,0,2]].concat();
        assert_eq!(jpeg_size(&oriented), None);
        assert_eq!(jpeg_size(b"not a JPEG"), None);
    }
}
