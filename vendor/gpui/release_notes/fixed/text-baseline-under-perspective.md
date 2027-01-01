gpui: Keep the letters of a line at one height under perspective. Each was rounded to a pixel at the scale it's rasterized at, which differs along the line, so they sat up to half a pixel apart.
