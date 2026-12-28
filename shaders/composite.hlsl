// Scene (tA) + its blur (tB) -> display-space image that content is drawn on.
float4 main(VSOut i) : SV_Target { return float4(underlay(i), 1); }
