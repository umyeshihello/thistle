#!/usr/bin/env python3
"""Draws the logo in the README. Needs Pillow.

Usage: python3 logo.py logo.png
"""
import sys
from PIL import Image,ImageDraw,ImageFilter
k='#15130f';b='#ead9b5';w='#fff2d3';s='#c6ae86';g='#a4ab78';p='#bc86aa';h='#f6c3ce'
im=Image.new('RGB',(128,128),b);d=ImageDraw.Draw(im)
def r(x,y,u,v,c=k):d.rectangle((x,y,u,v),c)
def l(a,c=k,n=1):d.line(a,c,n)
def shape(a,c,shade=None,width=2):
 m=Image.new('L',im.size);ImageDraw.Draw(m).polygon(a,255);im.paste(k,mask=m.filter(ImageFilter.MaxFilter(width*2+1)));im.paste(c,mask=m)
 if shade:
  for y in range(128):
   for x in range(y%2,128,2):
    if m.getpixel((x,y)) and shade(x,y):d.point((x,y),k)
def dots(x,y,u,v):
 for j in range(y,v+1):
  for i in range(x,u+1):
   if (i+j)%2==0:d.point((i,j),k)
r(15,45,119,115);r(10,40,115,111);r(12,42,113,109,w);r(12,53,113,54);r(104,55,104,109);r(12,100,103,100);r(13,101,103,109,b);r(105,55,113,109,b)
for y in range(43,53,2):r(14,y,111,y)
r(15,42,25,52,w);r(16,43,24,51);r(17,44,23,50,b);r(17,44,22,44,w);r(17,44,17,49,w)
dots(105,64,113,90);dots(22,101,94,109);r(105,63,113,63);r(105,91,113,91);r(21,101,21,109);r(95,101,95,109)
for i in range(4):
 r(109-i,57+i,109+i,57+i);r(109-i,97-i,109+i,97-i);r(14+i,105-i,14+i,105+i);r(102-i,105-i,102-i,105+i)
r(105,69,113,79);r(105,70,113,78,w);r(31,101,49,109);r(32,101,48,109,w)
for i in (0,3,6):l([(106+i,108),(112,102+i)])
# thistle
shape([(60,99),(61,77),(64,56),(69,56),(66,80),(65,99)],g,lambda x,y:x>=65)
leaf=[(61,94),(53,88),(44,89),(47,85),(34,83),(39,80),(28,75),(33,74),(24,64),(39,69),(38,64),(48,73),(49,68),(55,79),(57,76),(62,89)]
for side in (0,1):
 def t(a):return [(round(128-x-(62-x)*.20),y-6) if side else (x,y) for x,y in a]
 shape(t(leaf),g,lambda x,y:y+7*side>0.68*(128-x if side else x)+52)
 l(t([(31,69),(51,81),(62,92)]),k,2);l(t([(35,70),(51,80)]),w)
shape([(51,40),(48,32),(42,24),(49,26),(45,17),(54,22),(52,12),(60,19),(61,9),(66,17),(70,7),(72,18),(79,11),(77,23),(86,17),(82,27),(90,25),(80,39),(77,44)],p,lambda x,y:y>33 or x>76)
for x,y,dx in [(49,23,7),(56,19,4),(63,16,1),(70,15,-2),(76,20,-4),(83,24,-6)]:
 l([(x,y),(x+dx,y+13)],k,2);l([(x-2,y),(x+dx-2,y+9)],h)
shape([(49,46),(45,37),(53,40),(52,33),(60,39),(65,32),(70,39),(78,33),(77,40),(85,37),(81,46),(83,46),(78,55),(71,60),(62,61),(54,57),(48,51),(46,46)],g,lambda x,y:(x>70 or y>51) and y>42)
for x,y in [(54,44),(65,43),(76,44),(60,50),(70,50),(65,56)]:
 l([(x-4,y-2),(x,y+2),(x+4,y-2)],k,2);l([(x-2,y-3),(x,y-1)],w)
r(50,100,78,100)
for x,y,a in [(29,24,6),(100,29,4),(89,56,3),(20,88,3),(39,12,2)]:
 for i in range(-a,a+1):
  z=0 if abs(i)>a//2 else a//2-abs(i);r(x-z,y+i,x+z,y+i)
 r(x-a,y,x+a,y)
im.resize((1024,1024),0).quantize(16).save(sys.argv[1],optimize=True)