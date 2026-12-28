float4 main(VSOut i) : SV_Target { return float4(tA.Load(int3(i.pos.xy, 0)).rgb, 1); }
