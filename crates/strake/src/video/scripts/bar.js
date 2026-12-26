// A field's value as a bar, with the value and its unit written over it.
const source = option("Field", "BARO.Alt");
const label = option("Label", "Altitude");
const low = option("From", 0);
const high = option("To", 100);
const color = option("Color", "#4ade80");
const value = field(source);

function draw(ctx, now) {
    const [w, h] = [ctx.width, ctx.height];
    const v = value.smooth(now.t);
    ctx.fillStyle = "rgba(0, 0, 0, 0.55)";
    ctx.fillRect(0, 0, w, h);
    if (Number.isFinite(v)) {
        ctx.fillStyle = color;
        ctx.globalAlpha = 0.7;
        ctx.fillRect(0, 0, w * Math.min(Math.max((v - low) / (high - low), 0), 1), h);
        ctx.globalAlpha = 1;
    }
    ctx.fillStyle = "white";
    ctx.font = Math.min(h * 0.6, w / 14);
    ctx.textBaseline = "middle";
    ctx.fillText(label, h * 0.2, h / 2);
    ctx.textAlign = "right";
    ctx.fillText(value.text(now.t), w - h * 0.2, h / 2);
}
