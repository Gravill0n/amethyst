// PopTracker 0.35.4 `MapWidget::calculateSrcAndDst` (ui/mapwidget.cpp:401-439, before its
// integer rounding and clipping, which an SVG viewBox doesn't need).

export type Size = { w: number; h: number };

/** The image rect shown in the viewport, as an SVG viewBox, and `base`: image px per screen px at
 * 1×, chosen so the whole image fits (letterboxed). Pan moves the image centre, in image px. */
export function view(
	img: Size,
	vp: Size,
	zoom = 1,
	pan: [number, number] = [0, 0],
) {
	const base = Math.max(img.w / vp.w, img.h / vp.h);
	const w = (base * vp.w) / zoom;
	const h = (base * vp.h) / zoom;
	return {
		x: img.w / 2 - pan[0] - w / 2,
		y: img.h / 2 - pan[1] - h / 2,
		w,
		h,
		base,
	};
}
export type View = ReturnType<typeof view>;
