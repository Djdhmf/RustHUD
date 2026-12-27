Texture2D<float4> source : register(t0);
SamplerState linear_clamp : register(s0);

cbuffer Settings : register(b0) {
    float white;  // Source value of normal white, or 0 when the source is already gamma encoded.
};

struct Corner {
    float4 position : SV_Position;
    float2 at : TEXCOORD;
};

// One triangle that covers the whole target.
Corner corner(uint id : SV_VertexID) {
    Corner o;
    o.at = float2((id << 1) & 2, id & 2);
    o.position = float4(o.at * float2(2, -2) + float2(-1, 1), 0, 1);
    return o;
}

// Keeps everything up to 80% of white and squeezes the rest, however bright, into what is left.
float3 tone(float3 light) {
    const float knee = 0.8;
    float peak = max(light.r, max(light.g, light.b));
    if (peak <= knee) return light;
    float over = (peak - knee) / (1 - knee);
    return light * ((knee + (1 - knee) * over / (1 + over)) / peak);
}

float3 color(float2 at) {
    float3 c = source.SampleLevel(linear_clamp, at, 0).rgb;
    if (white <= 0) return saturate(c);
    c = tone(max(c, 0) / white);
    return saturate(c <= 0.0031308 ? c * 12.92 : 1.055 * pow(abs(c), 1 / 2.4) - 0.055);
}

// The average of everything a target pixel covers. A single sample would skip source pixels when
// the picture gets smaller, which makes thin lines flicker.
float3 area(float2 at) {
    float2 size;
    source.GetDimensions(size.x, size.y);
    float2 covered = float2(ddx(at.x), ddy(at.y));
    float pixels = covered.x * size.x;
    // Between four pixels, one sample already is their average.
    int count = abs(pixels - 2) < 0.01 ? 1 : clamp((int)ceil(pixels - 0.01), 1, 6);
    float3 sum = 0;
    [loop] for (int y = 0; y < count; y++) {
        [loop] for (int x = 0; x < count; x++) {
            sum += color(at + covered * ((float2(x, y) + 0.5) / count - 0.5));
        }
    }
    return sum / (count * count);
}

// BT.709, limited range.
float luma(Corner i) : SV_Target {
    return 16.0 / 255 + 219.0 / 255 * dot(area(i.at), float3(0.2126, 0.7152, 0.0722));
}

float2 chroma(Corner i) : SV_Target {
    float3 c = area(i.at);
    float y = dot(c, float3(0.2126, 0.7152, 0.0722));
    return 128.0 / 255 + 224.0 / 255 * float2((c.b - y) / 1.8556, (c.r - y) / 1.5748);
}
