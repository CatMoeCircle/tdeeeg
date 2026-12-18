#version 330 core

layout(location = 0) in vec3 a_position;
layout(location = 1) in vec3 a_normal;
layout(location = 2) in vec2 a_uv;

uniform mat4 u_mvp;
uniform mat4 u_world;

out vec3 v_normal;
out vec2 v_uv;
out vec3 v_model_vertex;

void main() {
    v_uv = a_uv;
    v_normal = a_normal;
    v_model_vertex = a_position;
    gl_Position = u_mvp * vec4(a_position, 1.0);
}
