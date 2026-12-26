// An attitude indicator, from whichever messages the log has roll and pitch in.
const sky = option("Sky", "#3b82c4");
const ground = option("Ground", "#8a5a2b");
const span = option("Degrees shown", 60);

function draw(ctx, now) {
    if (now.roll === null || now.pitch === null) return;
    const r = Math.min(ctx.width, ctx.height) / 2;
    const perDegree = (2 * r) / span;
    ctx.translate(ctx.width / 2, ctx.height / 2);
    ctx.save();
    ctx.rotate((-now.roll * Math.PI) / 180);

    // The horizon cuts the round face: the sky is all of it, the ground the part below.
    ctx.fillStyle = sky;
    ctx.beginPath();
    ctx.arc(0, 0, r, 0, Math.PI * 2);
    ctx.fill();
    const y = Math.min(Math.max(now.pitch * perDegree, -r), r);
    const a = Math.asin(y / r);
    ctx.fillStyle = ground;
    ctx.beginPath();
    ctx.arc(0, 0, r, a, Math.PI - a);
    ctx.fill();

    ctx.lineWidth = r * 0.02;
    ctx.strokeStyle = "white";
    ctx.fillStyle = "white";
    ctx.font = r * 0.13;
    ctx.textBaseline = "middle";
    for (let d = -90; d <= 90; d += 10) {
        const at = (now.pitch - d) * perDegree;
        if (Math.abs(at) > r * 0.7) continue;
        const half = d === 0 ? Math.sqrt(r * r - at * at) : r * 0.25;
        ctx.beginPath();
        ctx.moveTo(-half, at);
        ctx.lineTo(half, at);
        ctx.stroke();
        if (d !== 0) ctx.fillText(String(Math.abs(d)), half + r * 0.05, at);
    }
    ctx.restore();

    // The aircraft, which stays level.
    ctx.strokeStyle = "#facc15";
    ctx.lineWidth = r * 0.05;
    ctx.beginPath();
    ctx.moveTo(-r * 0.5, 0);
    ctx.lineTo(-r * 0.15, 0);
    ctx.lineTo(0, r * 0.12);
    ctx.lineTo(r * 0.15, 0);
    ctx.lineTo(r * 0.5, 0);
    ctx.stroke();
}
