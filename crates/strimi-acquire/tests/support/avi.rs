// Expand a real movie list with a padded chunk and set the video format
// dimensions so that the same file exercises the UHD replacement path.
pub fn movie(key: &[u8; 4], tag: &[u8; 4], late: bool) -> Vec<u8> {
    let mut data = include_bytes!("../data/video.avi").to_vec();
    let find = |id| data.windows(4).position(|w| w == id).unwrap();
    let format = find(b"strf") + 8;
    let movi = find(b"movi");
    let index = find(b"idx1");
    data[format + 4..format + 8].copy_from_slice(&3840u32.to_le_bytes());
    data[format + 8..format + 12].copy_from_slice(&1600u32.to_le_bytes());
    let mut out = data[..movi - 8].to_vec();
    let info = [b"LIST\x10\0\0\0INFO".as_slice(), key, b"\x04\0\0\0", tag].concat();
    if !late {
        out.extend(&info);
    }
    out.extend(b"LIST");
    let size = index - movi + 8 + (1 << 21);
    out.extend((size as u32).to_le_bytes());
    out.extend(&data[movi..index]);
    out.extend(b"JUNK\xff\xff\x1f\0");
    out.resize(out.len() + (1 << 21), 0);
    out.extend(&data[index..]);
    if late {
        out.extend(&info);
    }
    let len = (out.len() - 8) as u32;
    out[4..8].copy_from_slice(&len.to_le_bytes());
    out
}
