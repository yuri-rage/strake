// A round gauge. Options appear in the panel; fields can be any expression the plots take.
const source = option("Field", "GPS.Spd");
const label = option("Label", "m/s");
const low = option("From", 0);
const high = option("To", 30);
const color = option("Color", "#60a5fa");
const value = field(source);

function draw(ctx, now) {
    const r = Math.min(ctx.width, ctx.height) / 2;
    const [from, to] = [Math.PI * 0.75, Math.PI * 2.25];
    const v = value.smooth(now.t);
    const share = Math.min(Math.max((v - low) / (high - low), 0), 1);
    ctx.translate(ctx.width / 2, ctx.height / 2);

    ctx.fillStyle = "rgba(0, 0, 0, 0.55)";
    ctx.beginPath();
    ctx.arc(0, 0, r, 0, Math.PI * 2);
    ctx.fill();

    ctx.lineWidth = r * 0.03;
    ctx.font = r * 0.17;
    ctx.fillStyle = "white";
    ctx.textAlign = "center";
    ctx.textBaseline = "middle";
    for (let i = 0; i <= 6; i++) {
        const a = from + ((to - from) * i) / 6;
        const [x, y] = [Math.cos(a), Math.sin(a)];
        ctx.beginPath();
        ctx.moveTo(x * r * 0.82, y * r * 0.82);
        ctx.lineTo(x * r * 0.94, y * r * 0.94);
        ctx.stroke();
        ctx.fillText(String(Math.round(low + ((high - low) * i) / 6)), x * r * 0.66, y * r * 0.66);
    }

    ctx.font = r * 0.26;
    ctx.fillText(Number.isFinite(v) ? v.toFixed(1) : "--", 0, r * 0.42);
    ctx.font = r * 0.15;
    ctx.fillText(label, 0, r * 0.68);
    if (!Number.isFinite(v)) return;

    ctx.rotate(from + (to - from) * share);
    ctx.fillStyle = color;
    ctx.beginPath();
    ctx.moveTo(-r * 0.12, -r * 0.04);
    ctx.lineTo(r * 0.78, 0);
    ctx.lineTo(-r * 0.12, r * 0.04);
    ctx.fill();
}
