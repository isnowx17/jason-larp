// Keeps the pixels the captured draw shaded (their record's first dword is not zero), for the stencil.
// Every row of the area holds every quad once: pixel (x, y) is record (x / 2) * 4 + (y % 2) * 2 + x % 2.
ByteAddressBuffer bench_pixels : register(t0, space9);
cbuffer bench_cb : register(b1, space9) { uint bench_w; uint bench_stride; uint bench_h; uint bench_quads; };

[RootSignature("SRV(t0, space=9), RootConstants(num32BitConstants=4, b1, space=9)")]
void main(float4 position : SV_Position)
{
    // A root view has no bounds: the record read is always one of the table's.
    uint x = min(uint(position.x), bench_w - 1u);
    uint y = uint(position.y);
    if (bench_pixels.Load((((x >> 1u) << 2u) + ((y & 1u) << 1u) + (x & 1u)) * bench_stride) == 0u)
        discard;
}
