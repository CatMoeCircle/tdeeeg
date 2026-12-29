#version 330 core

precision highp float;

uniform sampler2D u_star_texture;
uniform sampler2D u_flecks_texture;
uniform mat4 u_world;
uniform vec3 u_gradient_color_1;
uniform vec3 u_gradient_color_2;
uniform float u_x_offset;
uniform float u_alpha;
uniform float u_white;

in vec3 v_normal;
in vec2 v_uv;
in vec3 v_model_vertex;

out vec4 out_color;

void main() {
    vec3 pos = v_model_vertex / 100.0 + vec3(0.5);
    float spec_texture = texture(u_star_texture, v_uv).y * clamp(v_normal.z, 0.0, 1.0);

    float gradient_mix = distance(pos.xy, vec2(1.0));
    gradient_mix = gradient_mix - 0.05 * spec_texture;
    gradient_mix = clamp(gradient_mix, 0.0, 1.0);
    vec4 color = vec4(mix(u_gradient_color_1, u_gradient_color_2, gradient_mix), 1.0);

    vec3 norm = normalize((u_world * vec4(v_normal, 0.0)).xyz);
    vec3 flecks_normal = normalize(vec3(1.0) - texture(
        u_flecks_texture,
        (v_uv + 0.7 * vec2(-u_x_offset, u_x_offset)) * 2.0
    ).xyz);

    vec3 eye = normalize(vec3(0.0) - pos);
    vec3 light_pos = vec3(-3.0, -3.0, 20.0);
    float diffuse = max(dot(norm, normalize(light_pos - pos)), 0.0);

    float spec = 0.0;
    light_pos = vec3(-1.0, 0.7, 0.2);
    spec += spec_texture * clamp(2.0 * pow(max(dot(eye, reflect(-normalize(light_pos - pos), norm)), 0.0), 2.0), 0.0, 1.0) / 6.0;
    light_pos = vec3(8.0, 0.7, 0.5);
    spec += spec_texture * clamp(2.0 * pow(max(dot(eye, reflect(-normalize(light_pos - pos), norm)), 0.0), 2.0), 0.0, 1.0) / 6.0;
    light_pos = vec3(-3.0, -3.0, 0.5);
    spec += clamp(2.0 * pow(max(dot(eye, reflect(-normalize(light_pos - pos), norm)), 0.0), 2.0), 0.0, 1.0) / 4.0;
    light_pos = vec3(4.0, 3.0, 2.5);
    spec += clamp(1.5 * pow(max(dot(eye, reflect(-normalize(light_pos - pos), norm)), 0.0), 2.0), 0.0, 1.0) / 6.0;
    light_pos = vec3(-33.0, 0.5, 30.0);
    spec += clamp(2.0 * pow(max(dot(eye, reflect(-normalize(light_pos - pos), norm)), 0.0), 2.0), 0.0, 1.0) / 12.0;
    spec = clamp(spec, 0.0, 0.7);

    light_pos = vec3(10.0, 0.5, 3.3);
    spec += mix(0.8, 1.0, spec_texture) * clamp(2.0 * pow(max(dot(eye, reflect(-normalize(light_pos - pos), norm)), 0.0), 2.0), 0.0, 1.0) / 8.0;
    light_pos = vec3(-10.0, 0.5, 3.7);
    spec += mix(0.8, 1.0, spec_texture) * clamp(2.0 * pow(max(dot(eye, reflect(-normalize(light_pos - pos), norm)), 0.0), 2.0), 0.0, 1.0) / 8.0;
    light_pos = vec3(0.5, 12.0, 1.5);
    spec += mix(0.8, 1.0, spec_texture) * clamp(2.0 * pow(max(dot(eye, reflect(-normalize(light_pos - pos), norm)), 0.0), 2.0), 0.0, 1.0) / 8.0;
    spec = clamp(spec, 0.0, 0.9);

    color = mix(vec4(0.0), color, 0.8 + 0.3 * diffuse);
    vec4 spec_color = vec4(mix(1.8, 2.0, spec_texture) * u_gradient_color_1, 1.0);
    color = mix(color, spec_color, spec);

    float flecks_spec = 0.0;
    light_pos = vec3(1.2, -0.2, 0.5);
    flecks_spec += clamp(2.0 * pow(max(dot(eye, reflect(-normalize(light_pos - pos), norm)), 0.0), 2.0), 0.0, 1.0);
    color = mix(color, spec_color, clamp(flecks_spec * abs(v_normal.z) * flecks_normal.z, 0.2, 0.3) - 0.2);

    out_color = mix(color * u_alpha, vec4(1.0), u_white);
}
