#!/usr/bin/env python3
"""Rebuilds the PanoCraft logo masters (branding/kit/master) from exact geometry.

Wordmark: Inter Display SemiBold (SIL OFL), outlined with fontTools + HarfBuzz.
Needs: pip install fonttools uharfbuzz, and the Inter fonts installed.
"""
import os, math
import uharfbuzz as hb
from fontTools.ttLib import TTFont
from fontTools.pens.svgPathPen import SVGPathPen
from fontTools.pens.transformPen import TransformPen
OUT=os.path.join(os.path.dirname(os.path.abspath(__file__)), "master")
AMBRE="#F59E2C"; ENCRE="#121316"; BRUME="#E5E5EA"
def f(v): return f"{v:.2f}".rstrip("0").rstrip(".")
def rr4(x,y,w,h,r):
    tl,tr,br,bl=[min(v,w/2,h/2) for v in r]
    return (f"M{f(x+tl)} {f(y)} H{f(x+w-tr)} A{f(tr)} {f(tr)} 0 0 1 {f(x+w)} {f(y+tr)} V{f(y+h-br)} A{f(br)} {f(br)} 0 0 1 {f(x+w-br)} {f(y+h)} "
            f"H{f(x+bl)} A{f(bl)} {f(bl)} 0 0 1 {f(x)} {f(y+h-bl)} V{f(y+tl)} A{f(tl)} {f(tl)} 0 0 1 {f(x+tl)} {f(y)} Z")
COLS=[(72,198),(26,226),(52,186)]
def symbol_d(vgap=10, hgap=18, r=10, x0=24, x1=232, hy=140, ox=0, oy=0, s=1.0):
    w=(x1-x0-2*vgap)/3; d=[]
    T=lambda v: v*s
    for i,(t,b) in enumerate(COLS):
        x=x0+i*(w+vgap)
        d.append(rr4(ox+T(x),oy+T(t),T(w),T(hy-hgap/2-t),[T(r)]*4))
        d.append(rr4(ox+T(x),oy+T(hy+hgap/2),T(w),T(b-hy-hgap/2),[T(r)]*4))
    return " ".join(d)
STD=dict(vgap=10,hgap=18,r=10); SMALL=dict(vgap=22,hgap=28,r=16); REV=dict(vgap=12,hgap=20,r=10)
def doc(vb, title, body):
    w,h=vb.split()[2:]
    return f'<svg xmlns="http://www.w3.org/2000/svg" viewBox="{vb}" width="{f(float(w))}" height="{f(float(h))}" role="img" aria-labelledby="title">\n  <title id="title">{title}</title>\n{body}\n</svg>\n'
def write(name, s): open(os.path.join(OUT,name),"w").write(s)
# --- wordmark outlines (Inter Display SemiBold, OFL) ---
FONT="/usr/share/fonts/opentype/inter/InterDisplay-SemiBold.otf"
if not os.path.exists(FONT): FONT="/usr/share/fonts/opentype/inter/Inter-SemiBold.otf"
tt=TTFont(FONT); upem=tt["head"].unitsPerEm; gs=tt.getGlyphSet()
cap=tt["OS/2"].sCapHeight
blob=hb.Blob.from_file_path(FONT); face=hb.Face(blob); font=hb.Font(face)
buf=hb.Buffer(); buf.add_str("PanoCraft"); buf.guess_segment_properties()
hb.shape(font, buf, {"kern":True,"liga":True})
names=[tt.getGlyphName(i.codepoint) for i in buf.glyph_infos]
TRACK=-0.012*upem
def wordmark_d(x, baseline, cap_px):
    sc=cap_px/cap; pen=SVGPathPen(gs, ntos=lambda v: f(v)); pos=0
    for nm,p in zip(names, buf.glyph_positions):
        tp=TransformPen(pen,(sc,0,0,-sc,x+(pos+p.x_offset)*sc, baseline))
        gs[nm].draw(tp); pos+=p.x_advance+TRACK
    return pen.getCommands(), (pos-TRACK)*sc
# --- symbol masters (256 canvas) ---
for key,par,fill,suffix,title in [("std",STD,AMBRE,"","symbole"),("small",SMALL,AMBRE,"-small","symbole, petites tailles (≤ 32 px)"),("rev",REV,"#FFFFFF","-reversed","symbole inversé (blanc, fonds sombres)")]:
    write(f"panocraft-symbol{suffix}.svg", doc("0 0 256 256", f"PanoCraft — {title}", f'  <path fill="{fill}" d="{symbol_d(**par)}"/>'))
# bbox of symbol: x 24..232, y 26..226 (200 tall)
def lockup_h(sym_fill, word_fill, par=STD, title="logo horizontal"):
    C=96; s=1.6*C/200; H=256; cy=128
    sym=symbol_d(**par, ox=24-24*s, oy=cy-126*s, s=s)  # symbol centre y=126 in its own coords
    sym_w=208*s; colw=(208-20)/3*s
    x_word=24+sym_w+colw*0.8
    wd,ww=wordmark_d(x_word, cy+C/2, C)
    W=math.ceil(x_word+ww+24)
    body=f'  <g id="symbol"><path fill="{sym_fill}" d="{sym}"/></g>\n  <g id="wordmark"><path fill="{word_fill}" d="{wd}"/></g>'
    return doc(f"0 0 {f(W)} {H}", f"PanoCraft — {title}", body)
def lockup_v(sym_fill, word_fill, par=STD, title="logo empilé"):
    C=56; s=0.8; sym_h=200*s; gap=36
    wd0,ww=wordmark_d(0,0,C)
    W=math.ceil(max(ww,208*s)+64)
    ox=(W-208*s)/2-24*s; oy=32-26*s
    sym=symbol_d(**par, ox=ox, oy=oy, s=s)
    base=32+sym_h+gap+C
    wd,_=wordmark_d((W-ww)/2, base, C)
    H=math.ceil(base+32)
    body=f'  <g id="symbol"><path fill="{sym_fill}" d="{sym}"/></g>\n  <g id="wordmark"><path fill="{word_fill}" d="{wd}"/></g>'
    return doc(f"0 0 {f(W)} {f(H)}", f"PanoCraft — {title}", body)
write("panocraft-horizontal.svg", lockup_h(AMBRE, ENCRE))
write("panocraft-horizontal-dark.svg", lockup_h(AMBRE, BRUME, REV, "logo horizontal, fonds sombres"))
write("panocraft-stacked.svg", lockup_v(AMBRE, ENCRE))
write("panocraft-stacked-dark.svg", lockup_v(AMBRE, BRUME, REV, "logo empilé, fonds sombres"))
wd,ww=wordmark_d(24, 24+96, 96)
write("panocraft-wordmark.svg", doc(f"0 0 {math.ceil(ww+48)} 144", "PanoCraft — nom seul", f'  <path fill="{ENCRE}" d="{wd}"/>'))
print("font", os.path.basename(FONT), "upem", upem, "cap", cap, names)

# --- app icons: tile + symbol (standard for large, small cut for ≤48 px) ---
def app_icon(par, scale, name, title):
    # symbol bbox 208x200 centred, optical nudge up 2 %
    s=scale*256/208; ox=128-128*s; oy=128-126*s-256*0.01
    body=f'  <rect width="256" height="256" rx="56" fill="{ENCRE}"/>\n  <path fill="{AMBRE}" d="{symbol_d(**par, ox=ox, oy=oy, s=s)}"/>'
    write(name, doc("0 0 256 256", f"PanoCraft — {title}", body))
app_icon(STD, 0.66, "panocraft-app-icon.svg", "icône d'application")
app_icon(SMALL, 0.74, "panocraft-app-icon-small.svg", "icône d'application, petites tailles")
