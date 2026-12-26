// Camera/Params + shared helpers come from common.wgsl

struct VertexInput {
    @location(0) corner: vec2<f32>,
    @location(1) y_px: f32,
    @location(2) x_bin_rel: i32,
    @location(3) x_frac: f32,
    @location(4) radius_px: f32,
    @location(5) color: vec4<f32>,
};

struct VertexOutput {
    @builtin(position) pos: vec4<f32>,
    @location(0) local: vec2<f32>,
    @location(1) color: vec4<f32>,
    @location(2) chart_x: f32,
    @location(3) radius_px: f32,
};

@vertex
fn vs_main(input: VertexInput) -> VertexOutput {

    let col_w = params.grid.x;
    let now_bucket_rel_f = params.origin.x;

    let x_trade = f32(input.x_bin_rel) + input.x_frac;
    let center_x = bucket_rel_to_chart_x(x_trade, now_bucket_rel_f, col_w);
    let center = vec2<f32>(center_x, input.y_px);
    let corner = input.corner * 2.0;
    let chart_pos = center + corner * input.radius_px;

    var out: VertexOutput;
    out.pos = chart_to_clip(chart_pos);
    out.local = corner;
    out.color = input.color;
    out.chart_x = chart_pos.x;
    out.radius_px = input.radius_px;

    return out;
}

@fragment
fn fs_main(input: VertexOutput) -> @location(0) vec4<f32> {
    let d_px = length(input.local) * input.radius_px;

    let feather_px = 1.0;
    let r = input.radius_px;
    let inner = max(r - feather_px, 0.0);
    let outer = max(r, 1e-6);

    let a = 1.0 - smoothstep(inner, outer, d_px);
    if (a <= 0.0) {
        discard;
    }

    let is_impact = input.color.a > 0.92;
    let border_w = select(1.4, 2.3, is_impact);
    let edge_hi = max(inner, 0.5);
    let edge_lo = max(edge_hi - border_w, 0.0);
    let rim = select(smoothstep(edge_lo, edge_hi, d_px), 1.0, r <= 3.0);

    let core_alpha = select(0.46, 0.56, is_impact);
    let rim_alpha = 0.96;
    let bright_rgb = min(input.color.rgb * 1.25 + vec3<f32>(0.10), vec3<f32>(1.0));
    let rim_rgb = select(bright_rgb, vec3<f32>(1.0, 0.84, 0.30), is_impact);

    let out_rgb = mix(input.color.rgb, rim_rgb, rim);
    let out_a = mix(core_alpha, rim_alpha, rim) * a * fade_factor(input.chart_x);
    return vec4<f32>(out_rgb * out_a, out_a);
}