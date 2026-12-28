// Premultiplied page content or labels.
float4 main(VSOut i) : SV_Target { return tA.Load(int3(i.pos.xy, 0)); }
