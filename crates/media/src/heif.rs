//! Minimal HEIF (ISO/IEC 23008-12) writer for HEVC-coded images, plus a reader for the few
//! properties decoding needs (colour description, alpha, grid, crop).
//!
//! Pictures up to 8192 px a side are one `hvc1` item, cropped to odd sizes with `clap`, the
//! layout libheif writes; about 3 % smaller than tiles. Larger ones use
//! Apple's camera layout: equal tiles, each a hidden `hvc1` item coded as its own IDR picture
//! (all sharing one `hvcC`), put together and cropped by a `grid` item. Grids have no size
//! limit from HEVC levels (scrolling captures can be taller than HEVC's 16 888 px) and stay
//! within what hardware decoders handle. Both open in Photos/Preview, libheif and
//! FFmpeg ≥ 7.1.

use crate::MediaError;

/// The parameter sets and per-tile pictures of an Annex-B HEVC stream.
#[derive(Debug, Default)]
pub(crate) struct HevcTiles {
    pub vps: Vec<u8>,
    pub sps: Vec<u8>,
    pub pps: Vec<u8>,
    /// One entry per picture: its VCL NAL units, each prefixed with a 4-byte length.
    pub pictures: Vec<Vec<u8>>,
}

fn err(msg: impl Into<String>) -> MediaError {
    MediaError::Image(msg.into())
}

/// Splits an Annex-B stream into NAL units (start codes removed).
fn nal_units(stream: &[u8]) -> Vec<&[u8]> {
    let mut starts = Vec::new();
    let mut i = 0;
    while i + 3 <= stream.len() {
        if stream[i] == 0 && stream[i + 1] == 0 && stream[i + 2] == 1 {
            starts.push(i + 3);
            i += 3;
        } else {
            i += 1;
        }
    }
    starts
        .iter()
        .enumerate()
        .map(|(k, &s)| {
            let mut end = starts.get(k + 1).map_or(stream.len(), |n| n - 3);
            // Trailing zero bytes belong to the next (4-byte) start code.
            while end > s && stream[end - 1] == 0 {
                end -= 1;
            }
            &stream[s..end]
        })
        .filter(|n| n.len() > 2)
        .collect()
}

/// Groups the NAL units of `stream` into parameter sets and pictures.
pub(crate) fn split_hevc(stream: &[u8]) -> Result<HevcTiles, MediaError> {
    let mut out = HevcTiles::default();
    for nal in nal_units(stream) {
        let kind = (nal[0] >> 1) & 0x3f;
        match kind {
            32 if out.vps.is_empty() => out.vps = nal.to_vec(),
            33 if out.sps.is_empty() => out.sps = nal.to_vec(),
            34 if out.pps.is_empty() => out.pps = nal.to_vec(),
            0..=31 => {
                let first_slice = nal[2] & 0x80 != 0;
                if first_slice || out.pictures.is_empty() {
                    out.pictures.push(Vec::new());
                }
                let pic = out.pictures.last_mut().expect("picture");
                pic.extend_from_slice(&(nal.len() as u32).to_be_bytes());
                pic.extend_from_slice(nal);
            }
            _ => {}
        }
    }
    if out.vps.is_empty() || out.sps.is_empty() || out.pps.is_empty() || out.pictures.is_empty() {
        return Err(err("the HEVC encoder returned an incomplete stream"));
    }
    Ok(out)
}

/// Removes emulation-prevention bytes (`00 00 03` → `00 00`).
fn rbsp(nal: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(nal.len());
    let mut zeros = 0;
    for &b in nal {
        if zeros >= 2 && b == 3 {
            zeros = 0;
            continue;
        }
        zeros = if b == 0 { zeros + 1 } else { 0 };
        out.push(b);
    }
    out
}

struct Bits<'a> {
    data: &'a [u8],
    pos: usize,
}

impl Bits<'_> {
    fn bit(&mut self) -> Result<u32, MediaError> {
        let byte = *self
            .data
            .get(self.pos / 8)
            .ok_or_else(|| err("truncated SPS"))?;
        let b = (byte >> (7 - self.pos % 8)) & 1;
        self.pos += 1;
        Ok(u32::from(b))
    }

    fn ue(&mut self) -> Result<u32, MediaError> {
        let mut zeros = 0;
        while self.bit()? == 0 {
            zeros += 1;
            if zeros > 31 {
                return Err(err("invalid SPS"));
            }
        }
        let mut v = 1u64;
        for _ in 0..zeros {
            v = (v << 1) | u64::from(self.bit()?);
        }
        Ok((v - 1) as u32)
    }
}

/// `HEVCDecoderConfigurationRecord` (ISO/IEC 14496-15 §8.3.3) for the parameter sets.
pub(crate) fn hvcc(t: &HevcTiles) -> Result<Vec<u8>, MediaError> {
    let sps = rbsp(&t.sps[2..]);
    if sps.len() < 14 || (sps[0] >> 1) & 7 != 0 {
        return Err(err("unsupported SPS (sub-layers)"));
    }
    let ptl = &sps[1..13];
    let mut bits = Bits {
        data: &sps,
        pos: 13 * 8,
    };
    let _sps_id = bits.ue()?;
    let chroma = bits.ue()?;
    if chroma == 3 {
        bits.bit()?;
    }
    let _width = bits.ue()?;
    let _height = bits.ue()?;
    if bits.bit()? == 1 {
        for _ in 0..4 {
            bits.ue()?;
        }
    }
    let depth_luma = bits.ue()?;
    let depth_chroma = bits.ue()?;
    let mut c = Vec::with_capacity(64 + t.vps.len() + t.sps.len() + t.pps.len());
    c.push(1);
    c.extend_from_slice(ptl);
    c.extend_from_slice(&0xf000u16.to_be_bytes());
    c.push(0xfc);
    c.push(0xfc | chroma as u8);
    c.push(0xf8 | depth_luma as u8);
    c.push(0xf8 | depth_chroma as u8);
    c.extend_from_slice(&0u16.to_be_bytes());
    // constantFrameRate 0, one temporal layer, nested, 4-byte lengths.
    c.push((1 << 3) | (1 << 2) | 3);
    c.push(3);
    for (kind, nal) in [(32u8, &t.vps), (33, &t.sps), (34, &t.pps)] {
        c.push(0x80 | kind);
        c.extend_from_slice(&1u16.to_be_bytes());
        c.extend_from_slice(&(nal.len() as u16).to_be_bytes());
        c.extend_from_slice(nal);
    }
    Ok(c)
}

/// An HEVC-coded image ready to be written.
pub(crate) struct HeifImage<'a> {
    /// Displayed size.
    pub width: u32,
    pub height: u32,
    /// Size of each coded picture (≥ the displayed size, or a grid tile).
    pub coded_width: u32,
    pub coded_height: u32,
    /// 1×1: one `hvc1` item, cropped with `clap` when the coded size is larger.
    /// Otherwise a `grid` of hidden tiles.
    pub columns: u32,
    pub rows: u32,
    pub hvcc: &'a [u8],
    /// Row-major pictures, each the length-prefixed NAL units of one picture.
    pub pictures: &'a [Vec<u8>],
}

fn bx(kind: &[u8; 4], payload: &[u8]) -> Vec<u8> {
    let mut b = Vec::with_capacity(payload.len() + 8);
    b.extend_from_slice(&(payload.len() as u32 + 8).to_be_bytes());
    b.extend_from_slice(kind);
    b.extend_from_slice(payload);
    b
}

fn full_box(kind: &[u8; 4], version: u8, flags: u32, payload: &[u8]) -> Vec<u8> {
    let mut p = Vec::with_capacity(payload.len() + 4);
    p.push(version);
    p.extend_from_slice(&flags.to_be_bytes()[1..]);
    p.extend_from_slice(payload);
    bx(kind, &p)
}

fn u16b(v: u32) -> [u8; 2] {
    (v as u16).to_be_bytes()
}

/// sRGB primaries and transfer, BT.709 matrix, full range (what the encoder was given).
fn colr_nclx() -> Vec<u8> {
    let mut p = b"nclx".to_vec();
    p.extend_from_slice(&1u16.to_be_bytes());
    p.extend_from_slice(&13u16.to_be_bytes());
    p.extend_from_slice(&1u16.to_be_bytes());
    p.push(0x80);
    bx(b"colr", &p)
}

fn ispe(w: u32, h: u32) -> Vec<u8> {
    let mut p = w.to_be_bytes().to_vec();
    p.extend_from_slice(&h.to_be_bytes());
    full_box(b"ispe", 0, 0, &p)
}

/// Clean aperture keeping the top-left `w`×`h` of a `cw`×`ch` picture.
fn clap(w: u32, h: u32, cw: u32, ch: u32) -> Vec<u8> {
    let mut p = Vec::with_capacity(32);
    for v in [w, 1, h, 1] {
        p.extend_from_slice(&v.to_be_bytes());
    }
    // Offsets of the aperture centre from the picture centre, as fractions over 2.
    for (inner, outer) in [(w, cw), (h, ch)] {
        p.extend_from_slice(&(inner as i32 - outer as i32).to_be_bytes());
        p.extend_from_slice(&2u32.to_be_bytes());
    }
    bx(b"clap", &p)
}

enum Data<'a> {
    /// Stored in the `idat` box of `meta` (construction method 1).
    Idat(Vec<u8>),
    /// Stored in `mdat`.
    Mdat(&'a [u8]),
}

struct Item<'a> {
    kind: &'static [u8; 4],
    hidden: bool,
    data: Data<'a>,
    /// 1-based indices into the property list; bit 7 marks a property essential.
    props: Vec<u8>,
}

/// Writes a complete `.heic` file.
pub(crate) fn write(img: &HeifImage) -> Result<Vec<u8>, MediaError> {
    let n = img.pictures.len() as u32;
    if n != img.columns * img.rows || n == 0 || img.columns > 256 || img.rows > 256 {
        return Err(err(format!(
            "{} pictures for a {}×{} grid",
            img.pictures.len(),
            img.columns,
            img.rows
        )));
    }
    if n + 1 > u32::from(u16::MAX) {
        return Err(err("the image is too large for HEIC"));
    }
    const ESSENTIAL: u8 = 0x80;
    let pixi = full_box(b"pixi", 0, 0, &[3, 8, 8, 8]);
    // Shared properties: 1 hvcC, 2 coded ispe, 3 colr, 4 pixi.
    let mut props = vec![
        bx(b"hvcC", img.hvcc),
        ispe(img.coded_width, img.coded_height),
        colr_nclx(),
        pixi,
    ];
    let mut items = Vec::new();
    let mut dimg = None;
    if n == 1 {
        let mut own = vec![ESSENTIAL | 1, 2, 3, 4];
        if (img.coded_width, img.coded_height) != (img.width, img.height) {
            props.push(clap(
                img.width,
                img.height,
                img.coded_width,
                img.coded_height,
            ));
            own.push(ESSENTIAL | props.len() as u8);
        }
        items.push(Item {
            kind: b"hvc1",
            hidden: false,
            data: Data::Mdat(&img.pictures[0]),
            props: own,
        });
    } else {
        let large = img.width > 0xffff || img.height > 0xffff;
        let mut grid = vec![
            0u8,
            u8::from(large),
            (img.rows - 1) as u8,
            (img.columns - 1) as u8,
        ];
        if large {
            grid.extend_from_slice(&img.width.to_be_bytes());
            grid.extend_from_slice(&img.height.to_be_bytes());
        } else {
            grid.extend_from_slice(&u16b(img.width));
            grid.extend_from_slice(&u16b(img.height));
        }
        props.push(ispe(img.width, img.height));
        items.push(Item {
            kind: b"grid",
            hidden: false,
            data: Data::Idat(grid),
            props: vec![props.len() as u8, 3, 4],
        });
        for p in img.pictures {
            items.push(Item {
                kind: b"hvc1",
                hidden: true,
                data: Data::Mdat(p),
                props: vec![ESSENTIAL | 1, 2, 3, 4],
            });
        }
        dimg = Some((2..=n + 1).collect::<Vec<u32>>());
    }

    let ftyp = {
        let mut p = b"heic".to_vec();
        p.extend_from_slice(&0u32.to_be_bytes());
        p.extend_from_slice(b"mif1heic");
        bx(b"ftyp", &p)
    };
    let count = items.len() as u32;
    let meta = |mdat_start: u32| -> Vec<u8> {
        let hdlr = {
            let mut p = vec![0u8; 4];
            p.extend_from_slice(b"pict");
            p.extend_from_slice(&[0u8; 12]);
            p.push(0);
            full_box(b"hdlr", 0, 0, &p)
        };
        // The primary item is item 1.
        let pitm = full_box(b"pitm", 0, 0, &u16b(1));
        let mut iloc = vec![0x44, 0x00];
        iloc.extend_from_slice(&u16b(count));
        let mut iinf = u16b(count).to_vec();
        let mut ipma = count.to_be_bytes().to_vec();
        let mut idat = Vec::new();
        let mut offset = mdat_start;
        for (i, item) in items.iter().enumerate() {
            let id = i as u32 + 1;
            let (method, start, len) = match &item.data {
                Data::Idat(d) => {
                    idat.extend_from_slice(d);
                    (1u16, (idat.len() - d.len()) as u32, d.len() as u32)
                }
                Data::Mdat(d) => {
                    offset += d.len() as u32;
                    (0, offset - d.len() as u32, d.len() as u32)
                }
            };
            iloc.extend_from_slice(&u16b(id));
            iloc.extend_from_slice(&method.to_be_bytes());
            iloc.extend_from_slice(&0u16.to_be_bytes());
            iloc.extend_from_slice(&1u16.to_be_bytes());
            iloc.extend_from_slice(&start.to_be_bytes());
            iloc.extend_from_slice(&len.to_be_bytes());

            let mut infe = u16b(id).to_vec();
            infe.extend_from_slice(&0u16.to_be_bytes());
            infe.extend_from_slice(item.kind);
            infe.push(0);
            iinf.extend(full_box(b"infe", 2, u32::from(item.hidden), &infe));

            ipma.extend_from_slice(&u16b(id));
            ipma.push(item.props.len() as u8);
            ipma.extend_from_slice(&item.props);
        }
        let mut ipco = Vec::new();
        for p in &props {
            ipco.extend_from_slice(p);
        }
        let mut iprp = bx(b"ipco", &ipco);
        iprp.extend(full_box(b"ipma", 0, 0, &ipma));

        let mut p = hdlr;
        p.extend(pitm);
        p.extend(full_box(b"iloc", 1, 0, &iloc));
        p.extend(full_box(b"iinf", 0, 0, &iinf));
        if let Some(tiles) = &dimg {
            let mut d = u16b(1).to_vec();
            d.extend_from_slice(&u16b(tiles.len() as u32));
            for &t in tiles {
                d.extend_from_slice(&u16b(t));
            }
            p.extend(full_box(b"iref", 0, 0, &bx(b"dimg", &d)));
        }
        p.extend(bx(b"iprp", &iprp));
        if !idat.is_empty() {
            p.extend(bx(b"idat", &idat));
        }
        full_box(b"meta", 0, 0, &p)
    };

    let meta_len = meta(0).len();
    let mdat_payload: usize = img.pictures.iter().map(Vec::len).sum();
    let mdat_start = ftyp.len() + meta_len + 8;
    if mdat_start + mdat_payload > u32::MAX as usize {
        return Err(err("the image is too large for HEIC"));
    }
    let meta = meta(mdat_start as u32);
    debug_assert_eq!(meta.len(), meta_len);
    let mut out = Vec::with_capacity(mdat_start + mdat_payload);
    out.extend(ftyp);
    out.extend(meta);
    out.extend_from_slice(&(mdat_payload as u32 + 8).to_be_bytes());
    out.extend_from_slice(b"mdat");
    for p in img.pictures {
        out.extend_from_slice(p);
    }
    Ok(out)
}

// ------------------------------------------------------------------------------ reading

/// What decoding needs to know about an AVIF/HEIF file beyond what FFmpeg handles.
#[derive(Debug, Default, Clone, PartialEq)]
pub(crate) struct HeifInfo {
    /// The primary item is a `grid` of tiles.
    pub grid: bool,
    /// FFmpeg stream indices (`0:v:N`) of the primary item and its alpha image, when the
    /// primary item is a single coded picture with an auxiliary alpha image.
    pub alpha_streams: Option<(usize, usize)>,
    /// `colr` of type `nclx`: colour primaries (1 = sRGB/BT.709, 12 = Display P3).
    pub primaries: Option<u16>,
    /// `colr` of type `prof`/`rICC`: the ICC profile.
    pub icc: Option<Vec<u8>>,
    /// Size of the primary item before rotation (`ispe`, or `clap` when cropped).
    pub size: Option<(u32, u32)>,
    /// The clean aperture (`clap`) of the primary item: left, top, width, height in the
    /// coded picture.
    pub crop: Option<(u32, u32, u32, u32)>,
    /// The primary item is turned by `irot` (a quarter turn or more) or mirrored by `imir`.
    pub transformed: bool,
    /// Number of coded pictures in the file (FFmpeg streams), tiles included.
    pub coded: usize,
}

/// Iterates the boxes in `data` as `(type, payload)`.
fn boxes(data: &[u8]) -> impl Iterator<Item = ([u8; 4], &[u8])> {
    let mut pos = 0usize;
    std::iter::from_fn(move || {
        if pos + 8 > data.len() {
            return None;
        }
        let size32 = u32::from_be_bytes(data[pos..pos + 4].try_into().ok()?) as usize;
        let kind: [u8; 4] = data[pos + 4..pos + 8].try_into().ok()?;
        let (header, size) = match size32 {
            0 => (8, data.len() - pos),
            1 => {
                let s = u64::from_be_bytes(data.get(pos + 8..pos + 16)?.try_into().ok()?);
                (16, usize::try_from(s).ok()?)
            }
            s => (8, s),
        };
        if size < header || pos + size > data.len() {
            return None;
        }
        let payload = &data[pos + header..pos + size];
        pos += size;
        Some((kind, payload))
    })
}

fn be16(d: &[u8], at: usize) -> Option<u32> {
    Some(u32::from(u16::from_be_bytes(
        d.get(at..at + 2)?.try_into().ok()?,
    )))
}

fn be32(d: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_be_bytes(d.get(at..at + 4)?.try_into().ok()?))
}

/// Reads the `meta` box of an ISOBMFF image (AVIF or HEIF). `None` when it has none.
pub(crate) fn inspect(file: &[u8]) -> Option<HeifInfo> {
    let meta = boxes(file).find(|(k, _)| k == b"meta")?.1.get(4..)?;
    let mut primary = None;
    let mut types: Vec<(u32, [u8; 4])> = Vec::new();
    let mut props: Vec<([u8; 4], &[u8])> = Vec::new();
    let mut assoc: Vec<(u32, Vec<u32>)> = Vec::new();
    let mut auxl: Vec<(u32, Vec<u32>)> = Vec::new();
    for (kind, p) in boxes(meta) {
        match &kind {
            b"pitm" => {
                primary = if p.first() == Some(&0) {
                    be16(p, 4)
                } else {
                    be32(p, 4)
                }
            }
            b"iinf" => {
                let skip = if p.first() == Some(&0) { 6 } else { 8 };
                for (k, infe) in boxes(p.get(skip..)?) {
                    if &k != b"infe" || infe.first().copied()? < 2 {
                        continue;
                    }
                    let (id, at) = if infe[0] == 2 {
                        (be16(infe, 4)?, 8)
                    } else {
                        (be32(infe, 4)?, 10)
                    };
                    types.push((id, infe.get(at..at + 4)?.try_into().ok()?));
                }
            }
            b"iprp" => {
                for (k, q) in boxes(p) {
                    if &k == b"ipco" {
                        props.extend(boxes(q));
                    } else if &k == b"ipma" {
                        let version = *q.first()?;
                        let wide = q.get(3)? & 1 == 1;
                        let count = be32(q, 4)?;
                        let mut at = 8;
                        for _ in 0..count {
                            let id = if version < 1 {
                                at += 2;
                                be16(q, at - 2)?
                            } else {
                                at += 4;
                                be32(q, at - 4)?
                            };
                            let n = *q.get(at)?;
                            at += 1;
                            let mut list = Vec::new();
                            for _ in 0..n {
                                let index = if wide {
                                    at += 2;
                                    be16(q, at - 2)? & 0x7fff
                                } else {
                                    at += 1;
                                    u32::from(q[at - 1] & 0x7f)
                                };
                                list.push(index);
                            }
                            assoc.push((id, list));
                        }
                    }
                }
            }
            b"iref" => {
                let wide = p.first().copied()? >= 1;
                for (k, r) in boxes(p.get(4..)?) {
                    if &k != b"auxl" {
                        continue;
                    }
                    let id = |at| if wide { be32(r, at) } else { be16(r, at) };
                    let step = if wide { 4 } else { 2 };
                    let from = id(0)?;
                    let n = be16(r, step)? as usize;
                    let to = (0..n)
                        .filter_map(|i| id(step + 2 + i * step))
                        .collect::<Vec<_>>();
                    auxl.push((from, to));
                }
            }
            _ => {}
        }
    }
    let mut info = HeifInfo::default();
    if let Some(p) = primary {
        info.grid = types.iter().any(|(id, t)| *id == p && t == b"grid");
    }
    // FFmpeg makes one stream per coded item, in `iinf` order.
    let coded: Vec<u32> = types
        .iter()
        .filter(|(_, t)| t == b"av01" || t == b"hvc1")
        .map(|(id, _)| *id)
        .collect();
    info.coded = coded.len();
    let is_alpha = |item: u32| {
        assoc
            .iter()
            .filter(|(id, _)| *id == item)
            .flat_map(|(_, l)| l)
            .filter_map(|&i| props.get((i as usize).checked_sub(1)?))
            .any(|(k, p)| {
                k == b"auxC" && {
                    let urn = p.get(4..).unwrap_or_default();
                    urn.starts_with(b"urn:mpeg:mpegB:cicp:systems:auxiliary:alpha")
                        || urn.starts_with(b"urn:mpeg:hevc:2015:auxid:1")
                }
            })
    };
    if let Some(p) = primary
        && let Some(main) = coded.iter().position(|&i| i == p)
    {
        info.alpha_streams = auxl
            .iter()
            .filter(|(from, to)| to.contains(&p) && is_alpha(*from))
            .find_map(|(from, _)| coded.iter().position(|i| i == from))
            .map(|alpha| (main, alpha));
    }
    // Colour of the primary item, else the first one in the file (grid tiles carry it).
    let primary_props: Vec<u32> = primary
        .and_then(|p| assoc.iter().find(|(id, _)| *id == p))
        .map(|(_, l)| l.clone())
        .unwrap_or_default();
    let own = || {
        primary_props
            .iter()
            .filter_map(|&i| props.get((i as usize).checked_sub(1)?))
    };
    info.size = own()
        .find(|(k, _)| k == b"ispe")
        .and_then(|(_, p)| Some((be32(p, 4)?, be32(p, 8)?)));
    // A clean aperture crops the coded picture around its centre.
    if let (Some((_, p)), Some((cw, ch))) = (own().find(|(k, _)| k == b"clap"), info.size) {
        let frac = |at, signed: bool| -> Option<f64> {
            let n = be32(p, at)?;
            let n = if signed {
                f64::from(n as i32)
            } else {
                f64::from(n)
            };
            Some(n / f64::from(be32(p, at + 4)?.max(1)))
        };
        if let (Some(w), Some(h), Some(dx), Some(dy)) = (
            frac(0, false),
            frac(8, false),
            frac(16, true),
            frac(24, true),
        ) {
            let left = (f64::from(cw) - w) / 2.0 + dx;
            let top = (f64::from(ch) - h) / 2.0 + dy;
            let (w, h) = (w.round() as u32, h.round() as u32);
            let (left, top) = (left.round().max(0.0) as u32, top.round().max(0.0) as u32);
            if w > 0 && h > 0 && left + w <= cw && top + h <= ch {
                info.crop = Some((left, top, w, h));
                info.size = Some((w, h));
            }
        }
    }
    info.transformed =
        own().any(|(k, p)| k == b"imir" || (k == b"irot" && p.first().is_some_and(|a| a & 3 != 0)));
    let colr = own().chain(props.iter()).find(|(k, _)| k == b"colr");
    if let Some((_, c)) = colr {
        match c.get(..4) {
            Some(b"nclx") => info.primaries = be16(c, 4).map(|v| v as u16),
            Some(b"prof" | b"rICC") => info.icc = Some(c[4..].to_vec()),
            _ => {}
        }
    }
    Some(info)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nal_splitting_handles_both_start_codes() {
        let s = [0, 0, 0, 1, 0x40, 1, 9, 0, 0, 1, 0x42, 1, 7, 0, 0];
        let n = nal_units(&s);
        assert_eq!(n, vec![&[0x40, 1, 9][..], &[0x42, 1, 7][..]]);
    }

    #[test]
    fn emulation_prevention_is_removed() {
        assert_eq!(rbsp(&[1, 0, 0, 3, 1, 0, 0, 3]), vec![1, 0, 0, 1, 0, 0]);
    }

    #[test]
    fn written_grid_reads_back() {
        let tiles = vec![vec![0, 0, 0, 2, 0x26, 1]; 4];
        let hvcc = [1u8; 23];
        let file = write(&HeifImage {
            width: 900,
            height: 700,
            coded_width: 512,
            coded_height: 512,
            columns: 2,
            rows: 2,
            hvcc: &hvcc,
            pictures: &tiles,
        })
        .unwrap();
        assert_eq!(&file[4..12], b"ftypheic");
        let info = inspect(&file).unwrap();
        assert!(info.grid && info.crop.is_none() && info.alpha_streams.is_none());
        assert_eq!(info.primaries, Some(1));
        assert_eq!(info.size, Some((900, 700)));
        // The tiles are at the end, in order, where iloc says.
        assert!(file.ends_with(&tiles.concat()));
    }

    #[test]
    fn written_single_item_is_cropped() {
        let picture = vec![vec![0, 0, 0, 2, 0x26, 1]];
        let file = write(&HeifImage {
            width: 37,
            height: 513,
            coded_width: 64,
            coded_height: 514,
            columns: 1,
            rows: 1,
            hvcc: &[1u8; 23],
            pictures: &picture,
        })
        .unwrap();
        let info = inspect(&file).unwrap();
        assert!(!info.grid);
        assert_eq!(info.crop, Some((0, 0, 37, 513)));
        assert_eq!(info.size, Some((37, 513)));
    }
}
