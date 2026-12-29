#!/bin/sh
# Makes a folder of test pictures (all generated, no one's photos): make-pictures.sh DIR
# Needs ImageMagick 7 (magick).
set -e
FOLDER=${1:?folder}; mkdir -p "$FOLDER"; cd "$FOLDER"
picture_number=1
for picture_size in 6000x4000 4000x6000 5000x3800 1200x800 640x480; do
    magick -size $picture_size plasma:'#4b6b5a-#e6d5a7' -seed $picture_number "$(printf %02d $picture_number)-plasma-$picture_size.jpg"
    picture_number=$((picture_number+1))
done
magick -size 1600x1000 gradient:'#2d353b-#a7c080' -quality 90 06-gradient.webp
magick -size 800x600 xc:'#e69875' -fill '#2d353b' -draw 'circle 400,300 400,100' 07-circle.png
magick -size 240x240 xc:'#a7c080' -fill '#2d353b' -draw 'circle 120,120 120,40' \
    -delay 40 \( -size 240x240 xc:'#e69875' -fill '#2d353b' -draw 'rectangle 60,60 180,180' \) \
    -loop 0 08-animated.gif
printf 'not a picture' > 09-broken.png
ls
