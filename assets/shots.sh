#!/bin/sh
# Puts the pictures taken by shots.tape into the documentation.
for name in picker overview requests clients timeline heatmap security performance errors bots fields queries own-tab record group apikey filter console follow; do
    magick "target/demo/$name.png" -strip -quality 86 "docs/public/shots/$name.webp" || exit 1
done
