#version 330 core

precision highp float;

uniform sampler2D u_image;
uniform float u_opacity;

in vec2 v_uv;
out vec4 out_color;

void main() {
    out_color = texture(u_image, v_uv) * u_opacity;
}
