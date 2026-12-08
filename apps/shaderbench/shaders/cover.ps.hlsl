// Keeps the pixels the captured draw shaded (their record's first dword is not zero), for the stencil.
ByteAddressBuffer bench_pixels : register(t0, space9);
cbuffer bench_cb : register(b1, space9) { uint bench_w; uint bench_stride; uint bench_h; uint bench_pad; };

[RootSignature("SRV(t0, space=9), RootConstants(num32BitConstants=4, b1, space=9)")]
void main(float4 position : SV_Position)
{
    // A root view has no bounds: the record read is always one of the area's.
    uint x = min(uint(position.x), bench_w - 1u);
    uint y = min(uint(position.y), bench_h - 1u);
    if (bench_pixels.Load((y * bench_w + x) * bench_stride) == 0u)
        discard;
}
