use pdf_writer::{Content, Filter, Finish, Name, Pdf, Rect, Ref, Str};
use pdf_writer::types::{SystemInfo, TextRenderingMode, UnicodeCmap};
use crate::native::Image;
use eframe::egui::{Context,TextureHandle};
use std::{ffi::{c_char,c_void,CStr},collections::HashMap};

// ---------------------------------------------------------------------------
// Offline OCR (Apple Vision, via the append-only bridge in native.m).
//
// pdf() recognizes each page's *final processed* JPEG -- the exact bytes
// embedded in the page, already cropped/rotated/enhanced -- and overlays an
// invisible text layer aligned with the scan. The uncropped original is
// never read. Any failure (no camera context needed, undecodable bytes,
// Vision error, no text found) degrades gracefully to the previous
// image-only page. Everything runs on-device; no network is involved.
// ---------------------------------------------------------------------------

unsafe extern "C" {
    fn ocr_jpeg(jpeg:*const u8,len:usize,dest:*mut c_void,add:extern "C" fn(*mut c_void,*const f32,f32,*const c_char,f32)->bool)->bool;
}

/// One recognized text line: normalized Vision box (origin bottom-left,
/// y up), line rotation in degrees counterclockwise, text and confidence.
#[derive(Clone,Debug)]
pub struct OcrLine{
    pub rect:[f32;4], // x, y, width, height in 0..1
    pub angle:f32,    // degrees CCW; 0 = horizontal left-to-right
    pub text:String,
    pub confidence:f32,
}

pub fn recognize(jpeg:&[u8])->Vec<OcrLine>{
    extern "C" fn add(dest:*mut c_void,rect:*const f32,angle:f32,text:*const c_char,confidence:f32)->bool{
        if rect.is_null()||text.is_null(){return true}
        let rect=unsafe{std::slice::from_raw_parts(rect,4)};
        let text=unsafe{CStr::from_ptr(text)}.to_string_lossy().into_owned();
        let lines=unsafe{&mut *(dest as *mut Vec<OcrLine>)};
        lines.push(OcrLine{rect:[rect[0],rect[1],rect[2],rect[3]],angle,text,confidence});
        // Cap absurd results so a pathological page cannot bloat the PDF.
        lines.len()<5000
    }
    let mut lines=Vec::new();
    if jpeg.is_empty(){return lines}
    unsafe{ocr_jpeg(jpeg.as_ptr(),jpeg.len(),&raw mut lines as *mut c_void,add)};
    lines.into_iter().filter(|l|l.confidence>=0.3&&!l.text.trim().is_empty()&&l.rect.iter().all(|v|v.is_finite())).collect()
}

/// Helvetica advance widths (units of 1/1000 em) indexed by WinAnsi
/// (CP1252) character code 0..=255. These are the standard 14-font AFM
/// widths, so they agree with the metrics every PDF reader applies to the
/// built-in Helvetica used for the invisible text layer.
const HELVETICA_WIDTHS:[f32;256]=[
    0.,556.,556.,556.,556.,556.,556.,556., 0.,278.,278.,556.,556.,278.,556.,556.,
    556.,556.,556.,556.,556.,556.,556.,556., 556.,556.,0.,556.,556.,556.,556.,556.,
    278.,278.,355.,556.,556.,889.,667.,191., 333.,333.,389.,584.,278.,333.,278.,278.,
    556.,556.,556.,556.,556.,556.,556.,556., 556.,556.,278.,278.,584.,584.,584.,556.,
    1015.,667.,667.,722.,722.,667.,611.,778., 722.,278.,500.,667.,556.,833.,722.,778.,
    667.,778.,722.,667.,611.,722.,667.,944., 667.,667.,611.,278.,278.,278.,469.,556.,
    333.,556.,556.,500.,556.,556.,278.,556., 556.,222.,222.,500.,222.,833.,556.,556.,
    556.,556.,333.,500.,278.,556.,500.,722., 500.,500.,500.,334.,260.,334.,584.,556.,
    744.,556.,222.,556.,333.,1000.,556.,556., 333.,1000.,667.,333.,1000.,556.,611.,556.,
    556.,222.,222.,333.,333.,350.,556.,1000., 333.,1000.,500.,333.,944.,556.,500.,667.,
    278.,333.,556.,556.,556.,556.,260.,556., 333.,737.,370.,556.,584.,333.,737.,333.,
    400.,549.,333.,333.,333.,576.,537.,278., 333.,333.,365.,556.,834.,834.,834.,611.,
    667.,667.,667.,667.,667.,667.,1000.,722., 667.,667.,667.,667.,278.,278.,278.,278.,
    722.,722.,778.,778.,778.,778.,778.,584., 778.,722.,722.,722.,722.,667.,667.,611.,
    556.,556.,556.,556.,556.,556.,889.,500., 556.,556.,278.,278.,278.,278.,278.,278.,
    556.,556.,556.,556.,556.,556.,556.,549., 611.,556.,556.,556.,556.,500.,556.,500.,
];

/// Map a character to its WinAnsi (CP1252) code, or None if the standard
/// Helvetica encoding cannot represent it. ASCII is identity; the Latin-1
/// supplement (U+00A0..=U+00FF) maps directly except for the five codes
/// CP1252 leaves undefined, which fall back to the equivalent punctuation
/// in the 0x80..=0x9F range.
fn winansi_code(c:char)->Option<u8>{
    let cp=c as u32;
    if cp<128{return Some(cp as u8)}
    if (0xA0..=0xFF).contains(&cp){return Some(cp as u8)}
    Some(match c{
        '\u{201A}'=>0x82,'\u{0192}'=>0x83,'\u{201E}'=>0x84,'\u{2026}'=>0x85,
        '\u{2020}'=>0x86,'\u{2021}'=>0x87,'\u{02C6}'=>0x88,'\u{2030}'=>0x89,
        '\u{0160}'=>0x8A,'\u{2039}'=>0x8B,'\u{0152}'=>0x8C,'\u{017D}'=>0x8E,
        '\u{2018}'=>0x91,'\u{2019}'=>0x92,'\u{201C}'=>0x93,'\u{201D}'=>0x94,
        '\u{2022}'=>0x95,'\u{2013}'=>0x96,'\u{2014}'=>0x97,'\u{02DC}'=>0x98,
        '\u{2122}'=>0x99,'\u{0161}'=>0x9A,'\u{203A}'=>0x9B,'\u{0153}'=>0x9C,
        '\u{017E}'=>0x9E,'\u{0178}'=>0x9F,
        '\u{00AD}'=>0xAD,
        _=>return None,
    })
}

/// Advance width of a character at font size 1 (em units /1000), falling
/// back to the space width for characters the encoding cannot represent.
fn helvetica_width(c:char)->f32{
    winansi_code(c).map_or(HELVETICA_WIDTHS[b' ' as usize],|code|HELVETICA_WIDTHS[code as usize])
}

/// Replace sequences OCR sometimes emits for a single punctuation mark and
/// drop characters the invisible font cannot represent, so the text layer
/// stays clean for extraction. Only characters with a WinAnsi code pass:
/// ASCII plus the Latin-1 supplement and the CP1252 punctuation range, so
/// every kept character has a real Helvetica glyph and a ToUnicode entry.
fn clean(text:&str)->String{
    let mut out=String::with_capacity(text.len());
    let mut prev=' ';
    for c in text.chars(){
        match c{
            '\u{2018}'|'\u{2019}'|'\u{02BC}'|'\u{2032}'=>out.push('\''),
            '\u{201C}'|'\u{201D}'|'\u{2033}'=>out.push('"'),
            '\u{2013}'|'\u{2014}'|'\u{2212}'=>out.push('-'),
            '\u{00A0}'|'\u{2000}'..='\u{200B}'|'\u{202F}'|'\u{205F}'|'\u{3000}'=>out.push(' '),
            '\u{FFFD}'=>{},
            c if c.is_control()=>{},
            c if c.is_ascii()&&!c.is_ascii_graphic()&&c!=' '=>{},
            c if winansi_code(c).is_none()=>{},
            c=>{
                if c==' '&&prev==' '{continue}
                out.push(c);
            }
        }
        prev=out.chars().last().unwrap_or(' ');
    }
    out.trim().to_string()
}

/// Estimate a string's rendered width at font size 1 (em units /1000).
fn text_width(text:&str)->f32{text.chars().map(helvetica_width).sum()}

/// Split a recognized line into embeddable tokens. The bridge reports whole
/// lines, so words are split on spaces to place each word under its ink.
fn words(line:&str)->Vec<&str>{line.split_whitespace().collect()}

/// Build the /ToUnicode CMap for the invisible font. The font is the
/// standard 14 Helvetica with WinAnsiEncoding, so ASCII codes already mean
/// the right Unicode to every reader; only the non-ASCII codes actually
/// used (accented Latin letters, CP1252 punctuation) need explicit
/// mappings so names like "José García" extract verbatim.
fn to_unicode_cmap(lines:&[OcrLine])->Vec<u8>{
    let mut seen:HashMap<u8,char>=HashMap::new();
    for line in lines{
        for c in clean(&line.text).chars(){
            if let Some(code)=winansi_code(c){
                if code>=128{seen.entry(code).or_insert(c);}
            }
        }
    }
    let info=SystemInfo{registry:Str(b"Adobe"),ordering:Str(b"Identity"),supplement:0};
    let mut cmap=UnicodeCmap::<u8>::new(Name(b"Helvetica"),info);
    for (code,c) in &seen{cmap.pair(*code,*c);}
    cmap.finish()
}

/// Encode a word as 1-byte WinAnsi character codes for the simple font.
/// Characters without a code (already filtered by `clean`) become spaces.
fn encode_pdf_text(text:&str)->Vec<u8>{
    let mut bytes=Vec::with_capacity(text.len());
    for c in text.chars(){
        bytes.push(winansi_code(c).unwrap_or(b' '));
    }
    if bytes.is_empty(){bytes.push(b' ');}
    bytes
}

/// Rotate a point (in image points, origin bottom-left) about the box
/// center. `rad` is the text-line rotation in radians (CCW positive).
fn rotate(px:f32,py:f32,cx:f32,cy:f32,cos:f32,sin:f32)->(f32,f32){
    let dx=px-cx;let dy=py-cy;
    (cx+dx*cos-dy*sin,cy+dx*sin+dy*cos)
}

/// Emit one invisible text block for a page's OCR lines, in image-point
/// space (origin bottom-left, (iw, ih) is the processed image size). The
/// caller wraps this in the transform that maps image points onto the
/// page. Unknown or non-finite geometry is skipped rather than corrupting
/// the stream.
fn ocr_content(lines:&[OcrLine],iw:f32,ih:f32)->Vec<u8>{
    let mut content=Content::new();
    // Text operators are only valid inside a text object (BT...ET).
    content.begin_text();
    content.set_text_rendering_mode(TextRenderingMode::Invisible);
    content.set_font(Name(b"OcrFont"),1.0);
    for line in lines{
        let text=clean(&line.text);
        if text.is_empty(){continue}
        let [x,y,bw,bh]=line.rect;
        if !(bw>0.&&bh>0.){continue}
        let rad=line.angle.to_radians();
        let (cos,sin)=(rad.cos(),rad.sin());
        if !cos.is_finite()||!sin.is_finite(){continue}
        // Vision's boundingBox is already the axis-aligned box of the
        // (possibly rotated) line, and `angle` is its baseline direction.
        // Work in unrotated line space: baseline along +x through the box
        // center, font size from the line height. Each word's text matrix
        // is then rotated about the center, so glyphs run along the ink
        // instead of staying horizontal. (For angle +90, reading
        // bottom-to-top, the matrix below advances +y at x = box center.)
        let cx=(x+bw/2.)*iw;
        let cy=(y+bh/2.)*ih;
        // Horizontal extent before rotation: for near-vertical lines the
        // box width is the line height and the box height is the length.
        let vertical=line.angle.abs()>45.&&line.angle.abs()<135.;
        let (len,thick)=if vertical{(bh*ih,bw*iw)}else{(bw*iw,bh*ih)};
        let size=thick.clamp(1.,1000.);
        let tokens=words(&text);
        if tokens.is_empty()||len<=0.{continue}
        let total=text_width(&text)*size/1000.;
        // Fit every glyph and space into Vision's actual line bounds.
        // Centering an unscaled string can push initial letters off-page.
        let scale=len/total;
        let mut cursor=-len/2.;
        for word in &tokens{
            if word.is_empty(){continue}
            let ww=text_width(word)*size/1000.;
            if ww<=0.{continue}
            // Word origin in line space (baseline y = -size/3 below center
            // approximates the box's baseline), then rotate into place.
            let (rx,ry)=rotate(cx+cursor,cy-size/3.,cx,cy,cos,sin);
            if !rx.is_finite()||!ry.is_finite(){continue}
            content.set_text_matrix([scale*size*cos,scale*size*sin,-size*sin,size*cos,rx,ry]);
            content.show(Str(&encode_pdf_text(word)));
            // Advance by the width extractors will measure (stretched
            // glyphs + a real inter-word gap), otherwise adjacent words
            // touch and extract as one ("thetotal").
            cursor+=(ww+size*helvetica_width(' ')/1000.)*scale;
        }
    }
    content.end_text();
    content.finish()
}

#[derive(Clone,Copy,Debug)]
pub struct Quad(pub [[f32;2];4]);
impl Default for Quad{
    fn default()->Self{Self([[0.,0.],[1.,0.],[1.,1.],[0.,1.]])}
}
impl Quad{
    pub fn valid(&self)->bool{
        // Clockwise in screen coordinates. Reject folded or tiny crops.
        self.0.iter().flatten().all(|v|(0.0..=1.0).contains(v)) && (0..4).all(|i|{
            let [x,y]=self.0[i];
            let [a,b]=self.0[(i+1)%4];
            let [c,d]=self.0[(i+2)%4];
            (a-x)*(d-y)-(b-y)*(c-x)>0.005
        })
    }
}

#[derive(Clone,Copy,Default)]
pub struct Edits{pub crop:Option<Quad>,pub rotation:u8,pub mode:u8}
pub struct Page{
    pub source:Image,
    pub edits:Edits,
    pub preview:TextureHandle,
    page_size:[usize;2],
    jpeg:Vec<u8>,
}
impl Page{
    pub fn new(ctx:&Context,source:Image)->Option<Self>{Self::with(ctx,source,0,0)}
    /// New page with auto-detected crop plus an initial rotation and mode.
    pub fn with(ctx:&Context,source:Image,rotation:u8,mode:u8)->Option<Self>{
        let edits=Edits{crop:source.corners(),rotation,mode};
        let (preview,size,jpeg)=Self::render(ctx,&source,edits)?;
        Some(Self{source,edits,preview,page_size:size,jpeg})
    }
    fn render(ctx:&Context,source:&Image,edits:Edits)->Option<(TextureHandle,[usize;2],Vec<u8>)>{
        let image=source.process(edits.crop,edits.rotation,edits.mode)?;
        Some((image.texture(ctx,1440)?,image.size(),image.encode()?))
    }
    pub fn size(&self)->[usize;2]{self.page_size}
    /// Pixel density of the image as placed on its PDF page.
    pub fn print_ppi(&self) -> u32 {
        (72.0 / a4_layout(self.page_size).2).round() as u32
    }
    pub fn jpeg(&self)->&[u8]{&self.jpeg}
    /// Owned copy of exactly what the PDF embeds (final JPEG + pixel
    /// size). Holds no native handles, so it can move to a worker thread.
    pub fn snapshot(&self)->ExportPage{ExportPage{jpeg:self.jpeg.clone(),size:self.page_size}}
    pub fn apply(&mut self,ctx:&Context,edits:Edits)->bool{
        if let Some(result)=Self::render(ctx,&self.source,edits){
            (self.preview,self.page_size,self.jpeg)=result;
            self.edits=edits;
            true
        }else{false}
    }
}

/// Owned, thread-safe snapshot of one page's final processed JPEG and
/// pixel size -- the only data PDF export reads. Built on the UI thread
/// from `Page`, then moved to a worker for OCR + assembly.
pub struct ExportPage{
    pub jpeg:Vec<u8>,
    pub size:[usize;2],
}

pub fn pdf(pages:&[Page])->Vec<u8>{
    let snapshots:Vec<ExportPage>=pages.iter().map(|p|p.snapshot()).collect();
    pdf_from_snapshots(&snapshots)
}

fn a4_layout(size: [usize; 2]) -> (f32, f32, f32) {
    let [w, h] = size.map(|n| n as f32);
    let (pw, ph) = if w > h { (842.,595.) } else { (595.,842.) };
    (pw, ph, (pw/w).min(ph/h))
}

pub fn pdf_from_snapshots(pages:&[ExportPage])->Vec<u8>{
    // Recognize the final processed JPEG of every page up front. This is
    // the only image pdf() embeds, so the text layer can never describe
    // uncropped or unrotated content. A page with no lines (or a failed
    // recognition) keeps the plain image-only layout below.
    let recognized:Vec<Vec<OcrLine>>=pages.iter().map(|p|recognize(&p.jpeg)).collect();
    let has_text=recognized.iter().any(|l|!l.is_empty());

    let mut pdf=Pdf::new();
    let tree=Ref::new(2);
    pdf.catalog(Ref::new(1)).pages(tree);

    // Refs are allocated in one pass up front so the page tree, per-page
    // objects and the shared OCR font never collide. Layout is unchanged:
    // page / image / content per page, then the font objects at the end.
    let mut next=3;
    let mut alloc=move||{let r=Ref::new(next);next+=1;r};
    #[derive(Clone,Copy)]
    struct Slots{page:Ref,image:Ref,stream:Ref}
    let slots:Vec<Slots>=pages.iter().map(|_|{let p=alloc();let i=alloc();let s=alloc();Slots{page:p,image:i,stream:s}}).collect();
    let font_objs=if has_text{
        let font=alloc();let cmap=alloc();
        Some((font,cmap))
    }else{None};

    pdf.pages(tree).kids(slots.iter().map(|s|s.page)).count(pages.len() as i32);

    // One ToUnicode map for the whole document: every non-ASCII WinAnsi
    // code in any line, so accented Latin names map cleanly.
    let all_chars:Vec<OcrLine>=recognized.iter().flatten().cloned().collect();
    let cmap_bytes=if has_text{to_unicode_cmap(&all_chars)}else{Vec::new()};

    for ((slots_i,scan),lines) in slots.iter().zip(pages).zip(&recognized){
        let id=slots_i.page;
        let image=slots_i.image;
        let stream=slots_i.stream;
        let name=Name(b"Scan");
        let [w,h]=scan.size.map(|n|n as f32);
        let (pw,ph,scale)=a4_layout(scan.size);
        let (dw,dh)=(w*scale,h*scale);
        let mut page=pdf.page(id);
        page.media_box(Rect::new(0.,0.,pw,ph)).parent(tree).contents(stream);
        {
            let mut res=page.resources();
            res.x_objects().pair(name,image);
            if font_objs.is_some(){
                res.fonts().pair(Name(b"OcrFont"),font_objs.unwrap().0);
            }
        }
        page.finish();
        let mut object=pdf.image_xobject(image,&scan.jpeg);
        object.width(w as i32).height(h as i32).bits_per_component(8);
        object.filter(Filter::DctDecode);
        object.color_space().device_rgb();
        object.finish();
        let mut content=Content::new();
        content.save_state();
        content.transform([dw,0.,0.,dh,(pw-dw)/2.,(ph-dh)/2.]).x_object(name);
        content.restore_state();
        if !lines.is_empty(){
            // ocr_content emits image-point coordinates; map them onto
            // the same rectangle the image occupies on the page. The
            // scale is uniform (dw/w == dh/h), so the invisible glyphs
            // sit exactly on the ink, rotations included.
            let sx=dw/w;let sy=dh/h;
            content.transform([sx,0.,0.,sy,(pw-dw)/2.,(ph-dh)/2.]);
            let mut full=content.finish();
            full.push(b'\n');
            full.extend_from_slice(&ocr_content(lines,w,h));
            pdf.stream(stream,&full);
        }else{
            pdf.stream(stream,&content.finish());
        }
    }

    if let Some((font,cmap_ref))=font_objs{
        // Standard 14 Helvetica as a simple Type1 font: the BaseFont names
        // a font every reader supplies, so nothing is embedded and no
        // substitution warning can fire. WinAnsiEncoding gives 1-byte codes
        // for ASCII and accented Latin; the /Widths array carries the real
        // Helvetica metrics the layout model in ocr_content assumes, and
        // /ToUnicode maps the non-ASCII codes back to exact Unicode.
        {
            let mut font=pdf.type1_font(font);
            font.base_font(Name(b"Helvetica"))
                .encoding_predefined(Name(b"WinAnsiEncoding"))
                .first_char(0)
                .last_char(255)
                .widths(HELVETICA_WIDTHS)
                .to_unicode(cmap_ref);
        }
        pdf.cmap(cmap_ref,&cmap_bytes);
    }
    pdf.finish()
}
