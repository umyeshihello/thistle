#!/usr/bin/env python3
"""Draws the icon of the program. Needs cairosvg, numpy and Pillow.

Usage: python3 icon.py icon.png icon.ico
"""
import cairosvg,io,sys,numpy as np
from PIL import Image
ink='#17130f'; face='#ffedc6'; sand='#dfbc89'
t='M 230 333 C 341 322 397 266 432 183 Q 445 151 485 151 L 567 151 Q 618 151 606 206 L 578 332 L 713 332 C 751 332 761 353 753 387 L 744 426 Q 736 467 690 467 L 548 467 L 521 591 C 502 679 617 674 657 607 C 679 571 718 562 752 584 C 812 623 768 727 680 775 C 567 836 368 819 312 710 C 287 662 291 611 302 559 L 322 467 H 231 Q 181 467 192 420 L 202 370 Q 208 339 230 333 Z'
leaf='M 632 295 C 623 166 739 180 823 128 C 820 243 775 306 663 301 Q 737 254 766 201 Q 700 267 632 295 Z'
spark='M 201 547 Q 209 610 258 622 Q 206 638 189 705 Q 183 640 132 630 Q 185 609 201 547 Z'
def path(d,c,w=0,x=0,y=0):return f'<path transform="translate({x+35} {y}) {'translate(10 120) scale(.84)' if d==spark else ''}" d="{d}" fill="{c}" stroke="{ink}" stroke-linejoin="round" stroke-width="{w}"/>'
def render(s):return Image.open(io.BytesIO(cairosvg.svg2png(bytestring=f'<svg xmlns="http://www.w3.org/2000/svg" width="3072" height="3072" viewBox="0 0 1024 1024">{s}</svg>'.encode()))).convert('RGBA')
x=np.arange(3072,dtype='f')/3;y=x[:,None]
dist=((x+y+9)%18-9)**2+((x-y+9)%18-9)**2
def dots(img,r):img.paste(ink,(0,0,3072,3072),Image.fromarray(((dist<2*r*r)&(np.array(img.getchannel('A'))>128)).astype('uint8')*255))
def art(dotted=True,starred=True,line=25,zoom=1):
    """The drawing in full size. The rest is for small icons: without dots or
    the star, with other outlines, and with the letter and its leaf larger."""
    base=render(f'<rect width="1024" height="1024" rx="234" fill="{sand}"/>')
    def placed(s):return render(f'<g transform="translate(512 512) scale({zoom}) translate(-512 -512)">{s}</g>')
    if dotted:dots(base,np.clip((np.hypot(x-613,y-363)-390)/77,0,4.9))
    base.alpha_composite(placed(''.join(path(t,ink,line,-i*.83,i) for i in range(0,75,2))+(path(spark,ink,4) if starred else '')+path(leaf,ink,6)))
    letter=placed(path(t,face,line))
    if dotted:dots(letter,np.clip((y-.34*x-312)/88,0,4.3))
    base.alpha_composite(letter)
    return base
def main(png,ico):
    full=art()
    a=np.array(full); a[:,:,:3]=np.clip(a[:,:,:3].astype('i2')+np.random.default_rng(36).normal(0,7,(3072,3072,1)),0,255)
    Image.fromarray(a).resize((1024,1024),Image.Resampling.LANCZOS).save(png,optimize=True)
    # The sizes that Windows uses. Small ones are clearer without dots. The
    # grain cannot be seen in any, but would make the file larger.
    small=art(False,False,34,1.14)
    images=[(small if n<40 else full).resize((n,n),Image.Resampling.LANCZOS) for n in (16,20,24,32,40,48,64,128,256)]
    images[-1].save(ico,append_images=images[:-1],sizes=[i.size for i in images])
main(*sys.argv[1:3])
