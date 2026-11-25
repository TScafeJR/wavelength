// WebGL 1 and 2 drawn in software: shaders become JavaScript (see glsl.js) and triangles are filled here.
(function (glsl, platform) {
  'use strict';
  const { T, LAYOUT, baseAt } = glsl, SELF = Symbol('webgl');
  const MAX_SIZE = 8192, UNITS = 32, ATTRIBS = 16, MAX_PIXELS = 1 << 25;

  // ---- Constants ----
  const C1 = {}, C2 = {};
  const list = (into, text) => { for (const pair of text.trim().split(/\s+/)) { const [name, value] = pair.split('='); into[name] = Number(value); } };
  list(C1, `DEPTH_BUFFER_BIT=256 STENCIL_BUFFER_BIT=1024 COLOR_BUFFER_BIT=16384 POINTS=0 LINES=1 LINE_LOOP=2 LINE_STRIP=3 TRIANGLES=4 TRIANGLE_STRIP=5 TRIANGLE_FAN=6 ZERO=0 ONE=1 SRC_COLOR=768 ONE_MINUS_SRC_COLOR=769 SRC_ALPHA=770 ONE_MINUS_SRC_ALPHA=771 DST_ALPHA=772 ONE_MINUS_DST_ALPHA=773 DST_COLOR=774 ONE_MINUS_DST_COLOR=775 SRC_ALPHA_SATURATE=776 FUNC_ADD=32774 BLEND_EQUATION=32777 BLEND_EQUATION_RGB=32777 BLEND_EQUATION_ALPHA=34877 FUNC_SUBTRACT=32778 FUNC_REVERSE_SUBTRACT=32779 BLEND_DST_RGB=32968 BLEND_SRC_RGB=32969 BLEND_DST_ALPHA=32970 BLEND_SRC_ALPHA=32971 CONSTANT_COLOR=32769 ONE_MINUS_CONSTANT_COLOR=32770 CONSTANT_ALPHA=32771 ONE_MINUS_CONSTANT_ALPHA=32772 BLEND_COLOR=32773 ARRAY_BUFFER=34962 ELEMENT_ARRAY_BUFFER=34963 ARRAY_BUFFER_BINDING=34964 ELEMENT_ARRAY_BUFFER_BINDING=34965 STREAM_DRAW=35040 STATIC_DRAW=35044 DYNAMIC_DRAW=35048 BUFFER_SIZE=34660 BUFFER_USAGE=34661 CURRENT_VERTEX_ATTRIB=34342 FRONT=1028 BACK=1029 FRONT_AND_BACK=1032 CULL_FACE=2884 BLEND=3042 DITHER=3024 STENCIL_TEST=2960 DEPTH_TEST=2929 SCISSOR_TEST=3089 POLYGON_OFFSET_FILL=32823 SAMPLE_ALPHA_TO_COVERAGE=32926 SAMPLE_COVERAGE=32928 NO_ERROR=0 INVALID_ENUM=1280 INVALID_VALUE=1281 INVALID_OPERATION=1282 OUT_OF_MEMORY=1285 CW=2304 CCW=2305 LINE_WIDTH=2849 ALIASED_POINT_SIZE_RANGE=33901 ALIASED_LINE_WIDTH_RANGE=33902 CULL_FACE_MODE=2885 FRONT_FACE=2886 DEPTH_RANGE=2928 DEPTH_WRITEMASK=2930 DEPTH_CLEAR_VALUE=2931 DEPTH_FUNC=2932 STENCIL_CLEAR_VALUE=2961 STENCIL_FUNC=2962 STENCIL_FAIL=2964 STENCIL_PASS_DEPTH_FAIL=2965 STENCIL_PASS_DEPTH_PASS=2966 STENCIL_REF=2967 STENCIL_VALUE_MASK=2963 STENCIL_WRITEMASK=2968 STENCIL_BACK_FUNC=34816 STENCIL_BACK_FAIL=34817 STENCIL_BACK_PASS_DEPTH_FAIL=34818 STENCIL_BACK_PASS_DEPTH_PASS=34819 STENCIL_BACK_REF=36003 STENCIL_BACK_VALUE_MASK=36004 STENCIL_BACK_WRITEMASK=36005 VIEWPORT=2978 SCISSOR_BOX=3088 COLOR_CLEAR_VALUE=3106 COLOR_WRITEMASK=3107 UNPACK_ALIGNMENT=3317 PACK_ALIGNMENT=3333 MAX_TEXTURE_SIZE=3379 MAX_VIEWPORT_DIMS=3386 SUBPIXEL_BITS=3408 RED_BITS=3410 GREEN_BITS=3411 BLUE_BITS=3412 ALPHA_BITS=3413 DEPTH_BITS=3414 STENCIL_BITS=3415 POLYGON_OFFSET_UNITS=10752 POLYGON_OFFSET_FACTOR=32824 TEXTURE_BINDING_2D=32873 SAMPLE_BUFFERS=32936 SAMPLES=32937 SAMPLE_COVERAGE_VALUE=32938 SAMPLE_COVERAGE_INVERT=32939 COMPRESSED_TEXTURE_FORMATS=34467 DONT_CARE=4352 FASTEST=4353 NICEST=4354 GENERATE_MIPMAP_HINT=33170 BYTE=5120 UNSIGNED_BYTE=5121 SHORT=5122 UNSIGNED_SHORT=5123 INT=5124 UNSIGNED_INT=5125 FLOAT=5126 DEPTH_COMPONENT=6402 ALPHA=6406 RGB=6407 RGBA=6408 LUMINANCE=6409 LUMINANCE_ALPHA=6410 UNSIGNED_SHORT_4_4_4_4=32819 UNSIGNED_SHORT_5_5_5_1=32820 UNSIGNED_SHORT_5_6_5=33635 FRAGMENT_SHADER=35632 VERTEX_SHADER=35633 MAX_VERTEX_ATTRIBS=34921 MAX_VERTEX_UNIFORM_VECTORS=36347 MAX_VARYING_VECTORS=36348 MAX_COMBINED_TEXTURE_IMAGE_UNITS=35661 MAX_VERTEX_TEXTURE_IMAGE_UNITS=35660 MAX_TEXTURE_IMAGE_UNITS=34930 MAX_FRAGMENT_UNIFORM_VECTORS=36349 SHADER_TYPE=35663 DELETE_STATUS=35712 LINK_STATUS=35714 VALIDATE_STATUS=35715 ATTACHED_SHADERS=35717 ACTIVE_UNIFORMS=35718 ACTIVE_ATTRIBUTES=35721 SHADING_LANGUAGE_VERSION=35724 CURRENT_PROGRAM=35725 NEVER=512 LESS=513 EQUAL=514 LEQUAL=515 GREATER=516 NOTEQUAL=517 GEQUAL=518 ALWAYS=519 KEEP=7680 REPLACE=7681 INCR=7682 DECR=7683 INVERT=5386 INCR_WRAP=34055 DECR_WRAP=34056 VENDOR=7936 RENDERER=7937 VERSION=7938 NEAREST=9728 LINEAR=9729 NEAREST_MIPMAP_NEAREST=9984 LINEAR_MIPMAP_NEAREST=9985 NEAREST_MIPMAP_LINEAR=9986 LINEAR_MIPMAP_LINEAR=9987 TEXTURE_MAG_FILTER=10240 TEXTURE_MIN_FILTER=10241 TEXTURE_WRAP_S=10242 TEXTURE_WRAP_T=10243 TEXTURE_2D=3553 TEXTURE=5890 TEXTURE_CUBE_MAP=34067 TEXTURE_BINDING_CUBE_MAP=34068 TEXTURE_CUBE_MAP_POSITIVE_X=34069 TEXTURE_CUBE_MAP_NEGATIVE_X=34070 TEXTURE_CUBE_MAP_POSITIVE_Y=34071 TEXTURE_CUBE_MAP_NEGATIVE_Y=34072 TEXTURE_CUBE_MAP_POSITIVE_Z=34073 TEXTURE_CUBE_MAP_NEGATIVE_Z=34074 MAX_CUBE_MAP_TEXTURE_SIZE=34076 ACTIVE_TEXTURE=34016 REPEAT=10497 CLAMP_TO_EDGE=33071 MIRRORED_REPEAT=33648 FLOAT_VEC2=35664 FLOAT_VEC3=35665 FLOAT_VEC4=35666 INT_VEC2=35667 INT_VEC3=35668 INT_VEC4=35669 BOOL=35670 BOOL_VEC2=35671 BOOL_VEC3=35672 BOOL_VEC4=35673 FLOAT_MAT2=35674 FLOAT_MAT3=35675 FLOAT_MAT4=35676 SAMPLER_2D=35678 SAMPLER_CUBE=35680 VERTEX_ATTRIB_ARRAY_ENABLED=34338 VERTEX_ATTRIB_ARRAY_SIZE=34339 VERTEX_ATTRIB_ARRAY_STRIDE=34340 VERTEX_ATTRIB_ARRAY_TYPE=34341 VERTEX_ATTRIB_ARRAY_NORMALIZED=34922 VERTEX_ATTRIB_ARRAY_POINTER=34373 VERTEX_ATTRIB_ARRAY_BUFFER_BINDING=34975 IMPLEMENTATION_COLOR_READ_TYPE=35738 IMPLEMENTATION_COLOR_READ_FORMAT=35739 COMPILE_STATUS=35713 LOW_FLOAT=36336 MEDIUM_FLOAT=36337 HIGH_FLOAT=36338 LOW_INT=36339 MEDIUM_INT=36340 HIGH_INT=36341 FRAMEBUFFER=36160 RENDERBUFFER=36161 RGBA4=32854 RGB5_A1=32855 RGB565=36194 DEPTH_COMPONENT16=33189 STENCIL_INDEX8=36168 DEPTH_STENCIL=34041 RENDERBUFFER_WIDTH=36162 RENDERBUFFER_HEIGHT=36163 RENDERBUFFER_INTERNAL_FORMAT=36164 RENDERBUFFER_RED_SIZE=36176 RENDERBUFFER_GREEN_SIZE=36177 RENDERBUFFER_BLUE_SIZE=36178 RENDERBUFFER_ALPHA_SIZE=36179 RENDERBUFFER_DEPTH_SIZE=36180 RENDERBUFFER_STENCIL_SIZE=36181 FRAMEBUFFER_ATTACHMENT_OBJECT_TYPE=36048 FRAMEBUFFER_ATTACHMENT_OBJECT_NAME=36049 FRAMEBUFFER_ATTACHMENT_TEXTURE_LEVEL=36050 FRAMEBUFFER_ATTACHMENT_TEXTURE_CUBE_MAP_FACE=36051 COLOR_ATTACHMENT0=36064 DEPTH_ATTACHMENT=36096 STENCIL_ATTACHMENT=36128 DEPTH_STENCIL_ATTACHMENT=33306 NONE=0 FRAMEBUFFER_COMPLETE=36053 FRAMEBUFFER_INCOMPLETE_ATTACHMENT=36054 FRAMEBUFFER_INCOMPLETE_MISSING_ATTACHMENT=36055 FRAMEBUFFER_INCOMPLETE_DIMENSIONS=36057 FRAMEBUFFER_UNSUPPORTED=36061 FRAMEBUFFER_BINDING=36006 RENDERBUFFER_BINDING=36007 MAX_RENDERBUFFER_SIZE=34024 INVALID_FRAMEBUFFER_OPERATION=1286 UNPACK_FLIP_Y_WEBGL=37440 UNPACK_PREMULTIPLY_ALPHA_WEBGL=37441 CONTEXT_LOST_WEBGL=37442 UNPACK_COLORSPACE_CONVERSION_WEBGL=37443 BROWSER_DEFAULT_WEBGL=37444`);
  for (let i = 0; i < 32; i++) C1['TEXTURE' + i] = 33984 + i;
  list(C2, `READ_BUFFER=3074 UNPACK_ROW_LENGTH=3314 UNPACK_SKIP_ROWS=3315 UNPACK_SKIP_PIXELS=3316 PACK_ROW_LENGTH=3330 PACK_SKIP_ROWS=3331 PACK_SKIP_PIXELS=3332 COLOR=6144 DEPTH=6145 STENCIL=6146 RED=6403 RGB8=32849 RGB10_A2=32857 TEXTURE_BINDING_3D=32874 UNPACK_SKIP_IMAGES=32877 UNPACK_IMAGE_HEIGHT=32878 TEXTURE_3D=32879 TEXTURE_WRAP_R=32882 MAX_3D_TEXTURE_SIZE=32883 UNSIGNED_INT_2_10_10_10_REV=33640 MAX_ELEMENTS_VERTICES=33000 MAX_ELEMENTS_INDICES=33001 TEXTURE_MIN_LOD=33082 TEXTURE_MAX_LOD=33083 TEXTURE_BASE_LEVEL=33084 TEXTURE_MAX_LEVEL=33085 MIN=32775 MAX=32776 DEPTH_COMPONENT24=33190 MAX_TEXTURE_LOD_BIAS=34045 TEXTURE_COMPARE_MODE=34892 TEXTURE_COMPARE_FUNC=34893 CURRENT_QUERY=34917 QUERY_RESULT=34918 QUERY_RESULT_AVAILABLE=34919 STREAM_READ=35041 STREAM_COPY=35042 STATIC_READ=35045 STATIC_COPY=35046 DYNAMIC_READ=35049 DYNAMIC_COPY=35050 MAX_DRAW_BUFFERS=34852 DRAW_BUFFER0=34853 DRAW_BUFFER1=34854 DRAW_BUFFER2=34855 DRAW_BUFFER3=34856 DRAW_BUFFER4=34857 DRAW_BUFFER5=34858 DRAW_BUFFER6=34859 DRAW_BUFFER7=34860 MAX_FRAGMENT_UNIFORM_COMPONENTS=35657 MAX_VERTEX_UNIFORM_COMPONENTS=35658 SAMPLER_3D=35679 SAMPLER_2D_SHADOW=35682 FRAGMENT_SHADER_DERIVATIVE_HINT=35723 PIXEL_PACK_BUFFER=35051 PIXEL_UNPACK_BUFFER=35052 PIXEL_PACK_BUFFER_BINDING=35053 PIXEL_UNPACK_BUFFER_BINDING=35055 FLOAT_MAT2x3=35685 FLOAT_MAT2x4=35686 FLOAT_MAT3x2=35687 FLOAT_MAT3x4=35688 FLOAT_MAT4x2=35689 FLOAT_MAT4x3=35690 SRGB=35904 SRGB8=35905 SRGB8_ALPHA8=35907 COMPARE_REF_TO_TEXTURE=34894 RGBA32F=34836 RGB32F=34837 RGBA16F=34842 RGB16F=34843 VERTEX_ATTRIB_ARRAY_INTEGER=35069 MAX_ARRAY_TEXTURE_LAYERS=35071 MIN_PROGRAM_TEXEL_OFFSET=35076 MAX_PROGRAM_TEXEL_OFFSET=35077 MAX_VARYING_COMPONENTS=35659 TEXTURE_2D_ARRAY=35866 TEXTURE_BINDING_2D_ARRAY=35869 R11F_G11F_B10F=35898 UNSIGNED_INT_10F_11F_11F_REV=35899 RGB9_E5=35901 UNSIGNED_INT_5_9_9_9_REV=35902 TRANSFORM_FEEDBACK_BUFFER_MODE=35967 MAX_TRANSFORM_FEEDBACK_SEPARATE_COMPONENTS=35968 TRANSFORM_FEEDBACK_VARYINGS=35971 TRANSFORM_FEEDBACK_BUFFER_START=35972 TRANSFORM_FEEDBACK_BUFFER_SIZE=35973 TRANSFORM_FEEDBACK_PRIMITIVES_WRITTEN=35976 RASTERIZER_DISCARD=35977 MAX_TRANSFORM_FEEDBACK_INTERLEAVED_COMPONENTS=35978 MAX_TRANSFORM_FEEDBACK_SEPARATE_ATTRIBS=35979 INTERLEAVED_ATTRIBS=35980 SEPARATE_ATTRIBS=35981 TRANSFORM_FEEDBACK_BUFFER=35982 TRANSFORM_FEEDBACK_BUFFER_BINDING=35983 RGBA32UI=36208 RGB32UI=36209 RGBA16UI=36214 RGB16UI=36215 RGBA8UI=36220 RGB8UI=36221 RGBA32I=36226 RGB32I=36227 RGBA16I=36232 RGB16I=36233 RGBA8I=36238 RGB8I=36239 RED_INTEGER=36244 RGB_INTEGER=36248 RGBA_INTEGER=36249 SAMPLER_2D_ARRAY=36289 SAMPLER_2D_ARRAY_SHADOW=36292 SAMPLER_CUBE_SHADOW=36293 UNSIGNED_INT_VEC2=36294 UNSIGNED_INT_VEC3=36295 UNSIGNED_INT_VEC4=36296 INT_SAMPLER_2D=36298 INT_SAMPLER_3D=36299 INT_SAMPLER_CUBE=36300 INT_SAMPLER_2D_ARRAY=36303 UNSIGNED_INT_SAMPLER_2D=36306 UNSIGNED_INT_SAMPLER_3D=36307 UNSIGNED_INT_SAMPLER_CUBE=36308 UNSIGNED_INT_SAMPLER_2D_ARRAY=36311 DEPTH_COMPONENT32F=36012 DEPTH32F_STENCIL8=36013 FLOAT_32_UNSIGNED_INT_24_8_REV=36269 FRAMEBUFFER_ATTACHMENT_COLOR_ENCODING=33296 FRAMEBUFFER_ATTACHMENT_COMPONENT_TYPE=33297 FRAMEBUFFER_ATTACHMENT_RED_SIZE=33298 FRAMEBUFFER_ATTACHMENT_GREEN_SIZE=33299 FRAMEBUFFER_ATTACHMENT_BLUE_SIZE=33300 FRAMEBUFFER_ATTACHMENT_ALPHA_SIZE=33301 FRAMEBUFFER_ATTACHMENT_DEPTH_SIZE=33302 FRAMEBUFFER_ATTACHMENT_STENCIL_SIZE=33303 FRAMEBUFFER_DEFAULT=33304 UNSIGNED_INT_24_8=34042 DEPTH24_STENCIL8=35056 UNSIGNED_NORMALIZED=35863 DRAW_FRAMEBUFFER_BINDING=36006 READ_FRAMEBUFFER=36008 DRAW_FRAMEBUFFER=36009 READ_FRAMEBUFFER_BINDING=36010 RENDERBUFFER_SAMPLES=36011 FRAMEBUFFER_ATTACHMENT_TEXTURE_LAYER=36052 MAX_COLOR_ATTACHMENTS=36063 FRAMEBUFFER_INCOMPLETE_MULTISAMPLE=36182 MAX_SAMPLES=36183 HALF_FLOAT=5131 RG=33319 RG_INTEGER=33320 R8=33321 RG8=33323 R16F=33325 R32F=33326 RG16F=33327 RG32F=33328 R8I=33329 R8UI=33330 R16I=33331 R16UI=33332 R32I=33333 R32UI=33334 RG8I=33335 RG8UI=33336 RG16I=33337 RG16UI=33338 RG32I=33339 RG32UI=33340 VERTEX_ARRAY_BINDING=34229 R8_SNORM=36756 RG8_SNORM=36757 RGB8_SNORM=36758 RGBA8_SNORM=36759 SIGNED_NORMALIZED=36764 COPY_READ_BUFFER=36662 COPY_WRITE_BUFFER=36663 COPY_READ_BUFFER_BINDING=36662 COPY_WRITE_BUFFER_BINDING=36663 UNIFORM_BUFFER=35345 UNIFORM_BUFFER_BINDING=35368 UNIFORM_BUFFER_START=35369 UNIFORM_BUFFER_SIZE=35370 MAX_VERTEX_UNIFORM_BLOCKS=35371 MAX_FRAGMENT_UNIFORM_BLOCKS=35373 MAX_COMBINED_UNIFORM_BLOCKS=35374 MAX_UNIFORM_BUFFER_BINDINGS=35375 MAX_UNIFORM_BLOCK_SIZE=35376 MAX_COMBINED_VERTEX_UNIFORM_COMPONENTS=35377 MAX_COMBINED_FRAGMENT_UNIFORM_COMPONENTS=35379 UNIFORM_BUFFER_OFFSET_ALIGNMENT=35380 ACTIVE_UNIFORM_BLOCKS=35382 UNIFORM_TYPE=35383 UNIFORM_SIZE=35384 UNIFORM_BLOCK_INDEX=35386 UNIFORM_OFFSET=35387 UNIFORM_ARRAY_STRIDE=35388 UNIFORM_MATRIX_STRIDE=35389 UNIFORM_IS_ROW_MAJOR=35390 UNIFORM_BLOCK_BINDING=35391 UNIFORM_BLOCK_DATA_SIZE=35392 UNIFORM_BLOCK_ACTIVE_UNIFORMS=35394 UNIFORM_BLOCK_ACTIVE_UNIFORM_INDICES=35395 UNIFORM_BLOCK_REFERENCED_BY_VERTEX_SHADER=35396 UNIFORM_BLOCK_REFERENCED_BY_FRAGMENT_SHADER=35398 INVALID_INDEX=4294967295 MAX_VERTEX_OUTPUT_COMPONENTS=37154 MAX_FRAGMENT_INPUT_COMPONENTS=37157 MAX_SERVER_WAIT_TIMEOUT=37137 OBJECT_TYPE=37138 SYNC_CONDITION=37139 SYNC_STATUS=37140 SYNC_FLAGS=37141 SYNC_FENCE=37142 SYNC_GPU_COMMANDS_COMPLETE=37143 UNSIGNALED=37144 SIGNALED=37145 ALREADY_SIGNALED=37146 TIMEOUT_EXPIRED=37147 CONDITION_SATISFIED=37148 WAIT_FAILED=37149 SYNC_FLUSH_COMMANDS_BIT=1 VERTEX_ATTRIB_ARRAY_DIVISOR=35070 ANY_SAMPLES_PASSED=35887 ANY_SAMPLES_PASSED_CONSERVATIVE=36202 SAMPLER_BINDING=35097 RGB10_A2UI=36975 INT_2_10_10_10_REV=36255 TRANSFORM_FEEDBACK=36386 TRANSFORM_FEEDBACK_PAUSED=36387 TRANSFORM_FEEDBACK_ACTIVE=36388 TRANSFORM_FEEDBACK_BINDING=36389 TEXTURE_IMMUTABLE_FORMAT=37167 MAX_ELEMENT_INDEX=36203 TEXTURE_IMMUTABLE_LEVELS=33503 TIMEOUT_IGNORED=-1 MAX_CLIENT_WAIT_TIMEOUT_WEBGL=37447 RGBA8=32856 STENCIL=6146`);
  for (let i = 1; i < 8; i++) C2['COLOR_ATTACHMENT' + i] = 36064 + i;
  const K = { ...C1, ...C2 };

  // ---- Helpers for shaders ----
  const R = new Float64Array(4), f32 = new Float32Array(1), i32 = new Int32Array(f32.buffer), u32 = new Uint32Array(f32.buffer);
  const toHalf = (v) => { f32[0] = v; const x = u32[0], s = x >>> 16 & 0x8000, e = (x >>> 23 & 255) - 112, m = x & 0x7fffff; if (e >= 31) return s | 0x7c00 | ((x & 0x7fffffff) > 0x7f800000 ? 0x200 : 0); if (e <= 0) return e < -10 ? s : s | (m | 0x800000) >> 14 - e; return s | e << 10 | m >> 13; };
  const fromHalf = (h) => { const s = h & 0x8000 ? -1 : 1, e = h >> 10 & 31, m = h & 1023; return e === 0 ? s * m * 2 ** -24 : e === 31 ? m ? NaN : s * Infinity : s * (1 + m / 1024) * 2 ** (e - 15); };
  const clamp01 = (v) => v > 0 ? v < 1 ? v : 1 : 0;
  // What neighbouring pixels of a block of four had, for derivatives.
  const DEPTH = 512, seen = new Float64Array(4 * DEPTH * 4), quad = { on: false, recording: false, lane: 0, at: 0 };
  const H = {
    QD: quad,
    CI: (i, n) => i < 0 ? 0 : i >= n ? n - 1 : i, RE: (v) => { const f = Math.floor(v), d = v - f; return d < 0.5 ? f : d > 0.5 ? f + 1 : f % 2 ? f + 1 : f; }, SS: (a, b, x) => { const t = clamp01((x - a) / (b - a)); return t * t * (3 - 2 * t); },
    F2I: (v) => { f32[0] = v; return i32[0]; }, F2U: (v) => { f32[0] = v; return u32[0]; }, I2F: (v) => { i32[0] = v; return f32[0]; },
    packUnorm2x16: (x, y) => (Math.round(clamp01(y) * 65535) << 16 | Math.round(clamp01(x) * 65535)) >>> 0, packSnorm2x16: (x, y) => ((Math.round(Math.max(-1, Math.min(1, y)) * 32767) & 65535) << 16 | Math.round(Math.max(-1, Math.min(1, x)) * 32767) & 65535) >>> 0, packHalf2x16: (x, y) => (toHalf(y) << 16 | toHalf(x)) >>> 0,
    unpackUnorm2x16: (v) => { R[0] = (v & 65535) / 65535; R[1] = (v >>> 16) / 65535; }, unpackSnorm2x16: (v) => { R[0] = Math.max((v << 16 >> 16) / 32767, -1); R[1] = Math.max((v >> 16) / 32767, -1); }, unpackHalf2x16: (v) => { R[0] = fromHalf(v & 65535); R[1] = fromHalf(v >>> 16); },
    DX: (v) => { if (!quad.on) return 0; const at = quad.at++ & DEPTH - 1; if (quad.recording) { seen[(at * 4 + quad.lane) * 4] = v; return 0; } const row = quad.lane & 2; return seen[(at * 4 + row + 1) * 4] - seen[(at * 4 + row) * 4]; },
    DY: (v) => { if (!quad.on) return 0; const at = quad.at++ & DEPTH - 1; if (quad.recording) { seen[(at * 4 + quad.lane) * 4] = v; return 0; } const column = quad.lane & 1; return seen[(at * 4 + column + 2) * 4] - seen[(at * 4 + column) * 4]; },
    DW: (v) => { if (!quad.on) return 0; const at = quad.at++ & DEPTH - 1; if (quad.recording) { seen[(at * 4 + quad.lane) * 4] = v; return 0; } const row = quad.lane & 2, column = quad.lane & 1; return Math.abs(seen[(at * 4 + row + 1) * 4] - seen[(at * 4 + row) * 4]) + Math.abs(seen[(at * 4 + column + 2) * 4] - seen[(at * 4 + column) * 4]); },
    GL2: (s, ax, ay, bx, by) => s.ok ? 0.5 * Math.log2(Math.max((ax * s.w) ** 2 + (ay * s.h) ** 2, (bx * s.w) ** 2 + (by * s.h) ** 2)) : 0,
    GL3: (s, ax, ay, az, bx, by, bz) => { if (!s.ok) return 0; const k = s.shape === 1 ? 0.5 * s.w : 0, a = k ? (ax * ax + ay * ay + az * az) * k * k : (ax * s.w) ** 2 + (ay * s.h) ** 2 + (s.shape === 2 ? (az * s.d) ** 2 : 0), b = k ? (bx * bx + by * by + bz * bz) * k * k : (bx * s.w) ** 2 + (by * s.h) ** 2 + (s.shape === 2 ? (bz * s.d) ** 2 : 0); return 0.5 * Math.log2(Math.max(a, b)); },
    TX: sample, TF: fetch, TS: (s, level) => { const image = s.ok ? s.levels[s.base + level] : null; R[0] = image ? image.w : 0; R[1] = image ? image.h : 0; R[2] = image ? image.d : 0; },
  };

  // ---- Textures as shaders see them ----
  const wrapped = (i, n, mode) => { if (mode === 33071) return i < 0 ? 0 : i >= n ? n - 1 : i; if (mode === 10497) { i %= n; return i < 0 ? i + n : i; } i %= 2 * n; if (i < 0) i += 2 * n; return i < n ? i : 2 * n - 1 - i; };
  const compares = (f, a, b) => f === 513 ? a < b : f === 515 ? a <= b : f === 514 ? a === b : f === 516 ? a > b : f === 518 ? a >= b : f === 517 ? a !== b : f === 519;
  function texel(image, i, s, ref) {
    const data = image.data;
    if (image.n === 1) { const v = data[i]; R[0] = s.compare && v === v ? +compares(s.compare, ref, v) : v; R[1] = R[2] = 0; R[3] = 1; return; }
    const at = i * 4, k = image.scale; R[0] = data[at] * k; R[1] = data[at + 1] * k; R[2] = data[at + 2] * k; R[3] = data[at + 3] * k;
  }
  function level(image, s, u, v, z, linear, ox, oy, ref) {
    const w = image.w, h = image.h, x = u * w + ox, y = v * h + oy, sheet = z * w * h;
    if (!linear) { texel(image, sheet + wrapped(Math.floor(y), h, s.wrapT) * w + wrapped(Math.floor(x), w, s.wrapS), s, ref); return; }
    const fx = Math.floor(x - 0.5), fy = Math.floor(y - 0.5), a = x - 0.5 - fx, b = y - 0.5 - fy;
    const x0 = wrapped(fx, w, s.wrapS), x1 = wrapped(fx + 1, w, s.wrapS), y0 = sheet + wrapped(fy, h, s.wrapT) * w, y1 = sheet + wrapped(fy + 1, h, s.wrapT) * w;
    const wa = (1 - a) * (1 - b), wb = a * (1 - b), wc = (1 - a) * b, wd = a * b, data = image.data;
    if (image.n === 1) { if (s.compare) R[0] = wa * compares(s.compare, ref, data[y0 + x0]) + wb * compares(s.compare, ref, data[y0 + x1]) + wc * compares(s.compare, ref, data[y1 + x0]) + wd * compares(s.compare, ref, data[y1 + x1]); else R[0] = wa * data[y0 + x0] + wb * data[y0 + x1] + wc * data[y1 + x0] + wd * data[y1 + x1]; R[1] = R[2] = 0; R[3] = 1; return; }
    const p = (y0 + x0) * 4, q = (y0 + x1) * 4, r = (y1 + x0) * 4, t = (y1 + x1) * 4, k = image.scale;
    R[0] = (data[p] * wa + data[q] * wb + data[r] * wc + data[t] * wd) * k; R[1] = (data[p + 1] * wa + data[q + 1] * wb + data[r + 1] * wc + data[t + 1] * wd) * k;
    R[2] = (data[p + 2] * wa + data[q + 2] * wb + data[r + 2] * wc + data[t + 2] * wd) * k; R[3] = (data[p + 3] * wa + data[q + 3] * wb + data[r + 3] * wc + data[t + 3] * wd) * k;
  }
  function atLevel(s, n, u, v, w, face, linear, ox, oy, oz, ref) {
    const image = s.shape === 1 ? s.faces[face][n] : s.levels[n];
    if (s.shape < 2) { level(image, s, u, v, 0, linear, ox, oy, ref); return; }
    if (s.shape === 3) { level(image, s, u, v, Math.max(0, Math.min(image.d - 1, Math.floor(w + 0.5))), linear, ox, oy, ref); return; }
    const z = w * image.d + oz;
    if (!linear) { level(image, s, u, v, wrapped(Math.floor(z), image.d, s.wrapR), false, ox, oy, ref); return; }
    const fz = Math.floor(z - 0.5), c = z - 0.5 - fz; level(image, s, u, v, wrapped(fz, image.d, s.wrapR), true, ox, oy, ref); const a0 = R[0], a1 = R[1], a2 = R[2], a3 = R[3];
    level(image, s, u, v, wrapped(fz + 1, image.d, s.wrapR), true, ox, oy, ref); R[0] = a0 + (R[0] - a0) * c; R[1] = a1 + (R[1] - a1) * c; R[2] = a2 + (R[2] - a2) * c; R[3] = a3 + (R[3] - a3) * c;
  }
  // Plain pictures of bytes, which most textures are.
  function quickly(s, x, y) {
    const w = s.w, h = s.h, data = s.bytes, k = 1 / 255; x *= w; y *= h; if (!(x > -1e9 && x < 1e9 && y > -1e9 && y < 1e9)) x = y = 0;
    if (!s.magLinear) {
      let i = Math.floor(x) | 0, j = Math.floor(y) | 0; if (i < 0 || i >= w) i = wrapped(i, w, s.wrapS); if (j < 0 || j >= h) j = wrapped(j, h, s.wrapT);
      const at = (j * w + i) * 4; R[0] = data[at] * k; R[1] = data[at + 1] * k; R[2] = data[at + 2] * k; R[3] = data[at + 3] * k; return;
    }
    x -= 0.5; y -= 0.5; const fx = Math.floor(x), fy = Math.floor(y), a = x - fx, b = y - fy; let i = fx | 0, j = fy | 0, m = i + 1, n = j + 1;
    if (i < 0 || m >= w) { i = wrapped(i, w, s.wrapS); m = wrapped(m, w, s.wrapS); } if (j < 0 || n >= h) { j = wrapped(j, h, s.wrapT); n = wrapped(n, h, s.wrapT); }
    const p = (j * w + i) * 4, q = (j * w + m) * 4, r = (n * w + i) * 4, t = (n * w + m) * 4, wd = a * b * k, wb = a * k - wd, wc = b * k - wd, wa = k - wb - wc - wd;
    R[0] = data[p] * wa + data[q] * wb + data[r] * wc + data[t] * wd; R[1] = data[p + 1] * wa + data[q + 1] * wb + data[r + 1] * wc + data[t + 1] * wd; R[2] = data[p + 2] * wa + data[q + 2] * wb + data[r + 2] * wc + data[t + 2] * wd; R[3] = data[p + 3] * wa + data[q + 3] * wb + data[r + 3] * wc + data[t + 3] * wd;
  }
  function sample(s, x, y, z, mode, extra, ox, oy, oz, ref) {
    if (s.bytes !== null && mode === 0) { quickly(s, x, y); return; }
    if (!s.ok) { R[0] = R[1] = R[2] = 0; R[3] = 1; return; }
    let lod = mode === 0 ? extra > 15 ? 15 : extra < -15 ? -15 : extra : extra, face = 0;
    if (mode === 0 && quad.on && s.needsLevel) {
      const at = (quad.at++ & DEPTH - 1) * 16, lane = quad.lane * 4;
      if (quad.recording) { seen[at + lane] = x; seen[at + lane + 1] = y; seen[at + lane + 2] = z; R[0] = R[1] = R[2] = 0; R[3] = 1; }
      const row = at + (quad.lane & 2) * 4, column = at + (quad.lane & 1) * 4;
      if (!quad.recording) {
        let rho;
        if (s.shape === 1) {
          const ax = Math.abs(x), ay = Math.abs(y), az = Math.abs(z), m = ax >= ay && ax >= az ? 0 : ay >= az ? 1 : 2, k = s.w * 0.5; rho = 0;
          for (const [from, to] of [[row, row + 4], [column, column + 8]]) { const p = Math.abs(seen[from + m]) || 1e-9, q = Math.abs(seen[to + m]) || 1e-9; let sum = 0; for (let i = 0; i < 3; i++) if (i !== m) sum += (seen[to + i] / q - seen[from + i] / p) ** 2; rho = Math.max(rho, sum * k * k); }
        } else {
          const ux = (seen[row + 4] - seen[row]) * s.w, vx = (seen[row + 5] - seen[row + 1]) * s.h, uy = (seen[column + 8] - seen[column]) * s.w, vy = (seen[column + 9] - seen[column + 1]) * s.h, wx = s.shape === 2 ? (seen[row + 6] - seen[row + 2]) * s.d : 0, wy = s.shape === 2 ? (seen[column + 10] - seen[column + 2]) * s.d : 0;
          rho = Math.max(ux * ux + vx * vx + wx * wx, uy * uy + vy * vy + wy * wy);
        }
        lod += 0.5 * Math.log2(rho);
      }
    }
    if (s.compare) ref = clamp01(ref);
    if (s.shape === 1) {
      const ax = Math.abs(x), ay = Math.abs(y), az = Math.abs(z); let m, a, b;
      if (ax >= ay && ax >= az) { m = ax; face = x < 0 ? 1 : 0; a = x < 0 ? z : -z; b = -y; } else if (ay >= az) { m = ay; face = y < 0 ? 3 : 2; a = x; b = y < 0 ? -z : z; } else { m = az; face = z < 0 ? 5 : 4; a = z < 0 ? -x : x; b = -y; }
      x = (a / m + 1) / 2; y = (b / m + 1) / 2; if (m === 0) x = y = 0.5; z = 0;
    }
    if (x !== x || y !== y || z !== z) { x = y = z = 0; } else if (!(x < 1e9 && x > -1e9 && y < 1e9 && y > -1e9)) { x = y = 0; }
    if (!(lod > s.minLod)) lod = s.minLod; else if (lod > s.maxLod) lod = s.maxLod;
    if (lod <= 0 && mode !== 1 && !s.needsLevel || lod <= s.magSwitch) { atLevel(s, s.base, x, y, z, face, s.magLinear, ox, oy, oz, ref); return; }
    if (!s.mips) { atLevel(s, s.base, x, y, z, face, s.minLinear, ox, oy, oz, ref); return; }
    const top = s.max - s.base; if (lod > top) lod = top; if (!(lod > 0)) lod = 0;
    if (s.mips === 1) { atLevel(s, s.base + Math.ceil(lod + 0.5) - 1, x, y, z, face, s.minLinear, ox, oy, oz, ref); return; }
    const n = Math.floor(lod), f = lod - n; atLevel(s, s.base + n, x, y, z, face, s.minLinear, ox, oy, oz, ref);
    if (f > 0) { const a0 = R[0], a1 = R[1], a2 = R[2], a3 = R[3]; atLevel(s, s.base + n + 1, x, y, z, face, s.minLinear, ox, oy, oz, ref); R[0] = a0 + (R[0] - a0) * f; R[1] = a1 + (R[1] - a1) * f; R[2] = a2 + (R[2] - a2) * f; R[3] = a3 + (R[3] - a3) * f; }
  }
  function fetch(s, x, y, z, lod) {
    const image = s.levels && s.levels[s.base + lod]; R[0] = R[1] = R[2] = 0; R[3] = 1; if (!s.ok || !image) return;
    if (s.shape < 2) z = 0; if (x < 0 || y < 0 || z < 0 || x >= image.w || y >= image.h || z >= image.d) { R[3] = 0; return; } texel(image, (z * image.h + y) * image.w + x, NO_COMPARE, 0);
  }
  // Always of the same shape, which keeps the engine fast.
  class Sampled {
    constructor(texture, key, sampler, shadow) {
      this.bytes = null; this.w = 0; this.h = 0; this.d = 0; this.magLinear = false; this.wrapS = 0; this.wrapT = 0; this.wrapR = 0; this.ok = false; this.shape = 0; this.compare = 0; this.needsLevel = false; this.minLinear = false; this.mips = 0;
      this.base = 0; this.max = 0; this.minLod = 0; this.maxLod = 0; this.magSwitch = 0; this.levels = null; this.faces = null; this.version = texture ? texture.version : 0; this.key = key; this.sampler = sampler; this.shadow = shadow;
    }
  }
  const NO_COMPARE = { compare: 0 }, NO_TEXTURE = new Sampled(null, -1, null, false);

  // ---- Formats ----
  // For each: what it holds, what its channels are, and which kinds it is sampled or drawn to as.
  const F = new Map(); // internal format -> { kind: 'u8'|'f'|'i'|'u'|'d', channels, filter, draw, srgb, format, stencil }
  const format = (names, kind, channels, base, extra = {}) => { for (const name of names.split(' ')) F.set(K[name], { name, kind, channels, base: K[base], filter: kind === 'u8' || kind === 'f' && /16F|11F|E5|SNORM|A2$/.test(name), draw: true, ...extra }); };
  format('RGBA RGBA8 RGBA4 RGB5_A1', 'u8', 'rgba', 'RGBA'); format('RGB RGB8 RGB565', 'u8', 'rgb', 'RGB'); format('R8 RED', 'u8', 'r', 'RED'); format('RG8 RG', 'u8', 'rg', 'RG'); format('LUMINANCE', 'u8', 'l', 'LUMINANCE', { draw: false }); format('LUMINANCE_ALPHA', 'u8', 'la', 'LUMINANCE_ALPHA', { draw: false }); format('ALPHA', 'u8', 'a', 'ALPHA', { draw: false });
  format('SRGB8_ALPHA8', 'f', 'rgba', 'RGBA', { srgb: true, filter: true }); format('SRGB8 SRGB', 'f', 'rgb', 'RGB', { srgb: true, filter: true, draw: false });
  format('RGBA16F RGBA32F', 'f', 'rgba', 'RGBA'); format('RGB16F RGB32F RGB9_E5', 'f', 'rgb', 'RGB', { draw: false }); format('R11F_G11F_B10F', 'f', 'rgb', 'RGB'); format('R16F R32F', 'f', 'r', 'RED'); format('RG16F RG32F', 'f', 'rg', 'RG'); format('RGB10_A2', 'f', 'rgba', 'RGBA', { filter: true });
  format('R8_SNORM', 'f', 'r', 'RED', { draw: false }); format('RG8_SNORM', 'f', 'rg', 'RG', { draw: false }); format('RGB8_SNORM', 'f', 'rgb', 'RGB', { draw: false }); format('RGBA8_SNORM', 'f', 'rgba', 'RGBA', { draw: false });
  for (const [suffix, kind] of [['I', 'i'], ['UI', 'u']]) for (const bits of [8, 16, 32]) for (const [ch, channels] of [['R', 'r'], ['RG', 'rg'], ['RGB', 'rgb'], ['RGBA', 'rgba']]) format(`${ch}${bits}${suffix}`, kind, channels, (ch === 'R' ? 'RED' : ch) + '_INTEGER', { filter: false, draw: ch !== 'RGB' }); format('RGB10_A2UI', 'u', 'rgba', 'RGBA_INTEGER', { filter: false });
  format('DEPTH_COMPONENT DEPTH_COMPONENT16 DEPTH_COMPONENT24 DEPTH_COMPONENT32F', 'd', 'd', 'DEPTH_COMPONENT', { filter: false, draw: false }); format('DEPTH_STENCIL DEPTH24_STENCIL8 DEPTH32F_STENCIL8', 'd', 'd', 'DEPTH_STENCIL', { filter: false, draw: false, stencil: true }); format('STENCIL_INDEX8', 's', 's', 'NONE', { filter: false, draw: false, stencil: true });
  F.set(34836, { ...F.get(34836) });
  const channelsOf = (f) => ({ 6408: 4, 6407: 3, 6409: 1, 6410: 2, 6406: 1, 6403: 1, 33319: 2, 36249: 4, 36248: 3, 33320: 2, 36244: 1, 6402: 1, 34041: 1, 35904: 3, 35906: 4 }[f] || 0);
  const toLinear = (c) => c <= 0.04045 ? c / 12.92 : ((c + 0.055) / 1.055) ** 2.4, toSrgb = (c) => c <= 0.0031308 ? c * 12.92 : 1.055 * c ** (1 / 2.4) - 0.055;
  const LINEAR = Float32Array.from({ length: 256 }, (_, i) => toLinear(i / 255));
  const makeImage = (info, w, h, d = 1, samples = 1, deep = false) => {
    const count = w * h * d * samples; if (!(count <= MAX_PIXELS)) return null; const image = { info, w, h, d, samples, n: 4, scale: 1, data: null, stencil: null, format: 0 };
    if (info.kind === 'd') { image.n = 1; image.data = new Float32Array(count); if (samples >= 1 && deep) image.data.fill(1); } else if (info.kind === 'u8') { image.scale = 1 / 255; image.data = new Uint8Array(count * 4); if (!info.channels.includes('a')) for (let i = 3; i < count * 4; i += 4) image.data[i] = 255; }
    else if (info.kind === 'f') { image.data = new Float32Array(count * 4); if (!info.channels.includes('a')) for (let i = 3; i < count * 4; i += 4) image.data[i] = 1; } else if (info.kind === 'i') image.data = new Int32Array(count * 4); else if (info.kind === 'u') image.data = new Uint32Array(count * 4);
    if ((info.kind === 'i' || info.kind === 'u') && !info.channels.includes('a')) for (let i = 3; i < count * 4; i += 4) image.data[i] = 1;
    if (info.stencil) image.stencil = new Uint8Array(count); return image;
  };
  const VIEWS = { 5120: Int8Array, 5121: Uint8Array, 5122: Int16Array, 5123: Uint16Array, 5124: Int32Array, 5125: Uint32Array, 5126: Float32Array, 5131: Uint16Array, 36193: Uint16Array, 32819: Uint16Array, 32820: Uint16Array, 33635: Uint16Array, 34042: Uint32Array, 33640: Uint32Array, 35899: Uint32Array, 35902: Uint32Array, 36255: Uint32Array, 36269: Float32Array };
  const PACKED = new Set([32819, 32820, 33635, 34042, 33640, 35899, 35902, 36255]);
  const small = (v, bits) => { const m = bits - 5, e = v >> m & 31, f = v & (1 << m) - 1; return e === 0 ? f * 2 ** (-14 - m) : e === 31 ? f ? NaN : Infinity : (1 + f / (1 << m)) * 2 ** (e - 15); };
  // Takes one pixel apart; what is missing is left as it is.
  function unpack(data, i, format_, type, integer, out) {
    switch (type) {
      case 32819: { const v = data[i]; out[0] = (v >> 12) / 15; out[1] = (v >> 8 & 15) / 15; out[2] = (v >> 4 & 15) / 15; out[3] = (v & 15) / 15; return; }
      case 32820: { const v = data[i]; out[0] = (v >> 11) / 31; out[1] = (v >> 6 & 31) / 31; out[2] = (v >> 1 & 31) / 31; out[3] = v & 1; return; }
      case 33635: { const v = data[i]; out[0] = (v >> 11) / 31; out[1] = (v >> 5 & 63) / 63; out[2] = (v & 31) / 31; return; }
      case 33640: { const v = data[i], k = integer ? 1 : 1023; out[0] = (v & 1023) / k; out[1] = (v >>> 10 & 1023) / k; out[2] = (v >>> 20 & 1023) / k; out[3] = (v >>> 30) / (integer ? 1 : 3); return; }
      case 35899: { const v = data[i]; out[0] = small(v & 2047, 11); out[1] = small(v >>> 11 & 2047, 11); out[2] = small(v >>> 22, 10); return; }
      case 35902: { const v = data[i], k = 2 ** ((v >>> 27) - 24); out[0] = (v & 511) * k; out[1] = (v >>> 9 & 511) * k; out[2] = (v >>> 18 & 511) * k; return; }
      case 34042: out[0] = (data[i] >>> 8) / 16777215; out[1] = data[i] & 255; return;
    }
    const n = channelsOf(format_), k = integer || type === 5126 ? 1 : type === 5121 ? 255 : type === 5123 ? 65535 : type === 5125 ? 4294967295 : type === 5120 ? 127 : type === 5122 ? 32767 : 1;
    for (let c = 0; c < n; c++) { const raw = data[i + c]; out[c] = type === 5131 || type === 36193 ? fromHalf(raw) : k < 0 ? raw : Math.max(raw / k, -1); }
  }
  // Puts unpacked channels where the format keeps them.
  function put(image, at, px, format_) {
    const info = image.info, data = image.data;
    if (image.n === 1) { data[at] = clamp01(px[0]); if (image.stencil && format_ === 34041) image.stencil[at] = px[1]; return; }
    let r = px[0], g = px[1], b = px[2], a = px[3]; const ch = info.channels;
    if (ch === 'l') { g = b = r; a = 1; } else if (ch === 'la') { a = g; g = b = r; } else if (ch === 'a') { a = r; r = g = b = 0; } else if (ch === 'r') { g = b = 0; a = 1; } else if (ch === 'rg') { b = 0; a = 1; } else if (ch === 'rgb') a = 1;
    at *= 4;
    if (info.kind === 'u8') { data[at] = clamp01(r) * 255 + 0.5; data[at + 1] = clamp01(g) * 255 + 0.5; data[at + 2] = clamp01(b) * 255 + 0.5; data[at + 3] = clamp01(a) * 255 + 0.5; }
    else if (info.srgb) { data[at] = toLinear(clamp01(r)); data[at + 1] = toLinear(clamp01(g)); data[at + 2] = toLinear(clamp01(b)); data[at + 3] = clamp01(a); }
    else { data[at] = r; data[at + 1] = g; data[at + 2] = b; data[at + 3] = a; }
  }

  // ---- Objects ----
  class WebGLObject { get label() { return ''; } }
  const kind = (name) => { const Type = ({ [name]: class extends WebGLObject { } })[name]; Object.defineProperty(Type.prototype, Symbol.toStringTag, { value: name, configurable: true }); return Type; };
  const WebGLBuffer = kind('WebGLBuffer'), WebGLTexture = kind('WebGLTexture'), WebGLProgram = kind('WebGLProgram'), WebGLShader = kind('WebGLShader'), WebGLFramebuffer = kind('WebGLFramebuffer'), WebGLRenderbuffer = kind('WebGLRenderbuffer'), WebGLVertexArrayObject = kind('WebGLVertexArrayObject'), WebGLUniformLocation = kind('WebGLUniformLocation'), WebGLSampler = kind('WebGLSampler'), WebGLQuery = kind('WebGLQuery'), WebGLSync = kind('WebGLSync'), WebGLTransformFeedback = kind('WebGLTransformFeedback');
  class WebGLActiveInfo { constructor(name, type, size) { this.name = name; this.type = type; this.size = size; } }
  class WebGLShaderPrecisionFormat { constructor(a, b, c) { this.rangeMin = a; this.rangeMax = b; this.precision = c; } }
  class WebGLContextEvent extends platform.Event { constructor(type, init = {}) { super(type, init); this.statusMessage = init.statusMessage || ''; } }
  const inside = (o) => o === null || o === undefined ? null : o[SELF];
  const make = (Type, context, state) => { const o = new Type(); Object.defineProperty(o, SELF, { value: { ...state, context, object: o, deleted: false, version: 0 } }); return o; };
  const newVao = () => ({ attribs: Array.from({ length: ATTRIBS }, () => ({ enabled: false, buffer: null, size: 4, type: 5126, normalized: false, integer: false, stride: 0, offset: 0, divisor: 0 })), elements: null });

  // ---- The drawing buffer ----
  const SAMPLE_X = [-32, 96, -96, 32], SAMPLE_Y = [-96, -32, 32, 96]; // in 256ths of a pixel
  const COLOR = { ...F.get(K.RGBA8) }, OPAQUE = { ...F.get(K.RGB8) };
  const DEPTH_INFO = F.get(K.DEPTH24_STENCIL8);

  class Core {
    constructor(canvas, attributes, two) {
      const a = attributes || {}; this.canvas = canvas; this.two = two;
      this.attributes = { alpha: a.alpha !== false, antialias: a.antialias !== false, depth: a.depth !== false, desynchronized: false, failIfMajorPerformanceCaveat: false, powerPreference: a.powerPreference || 'default', premultipliedAlpha: a.premultipliedAlpha !== false, preserveDrawingBuffer: !!a.preserveDrawingBuffer, stencil: !!a.stencil, xrCompatible: false };
      this.error = 0; this.lost = false; this.extensions = new Map(); this.enabled = { webgl2: two }; this.dirty = false;
      this.state = { blend: false, cull: false, depth: false, stencil: false, scissor: false, offset: false, dither: true, discard: false, a2c: false, coverage: false };
      this.clearColor = [0, 0, 0, 0]; this.clearDepth = 1; this.clearStencil = 0; this.colorMask = [true, true, true, true]; this.depthMask = true; this.depthFunc = 513; this.depthRange = [0, 1]; this.cullMode = 1029; this.frontFace = 2305; this.lineWidth = 1; this.offset = [0, 0]; this.sampleCoverage = [1, false]; this.hint = new Map();
      this.blendEq = [32774, 32774]; this.blendFunc = [1, 0, 1, 0]; this.blendColor = [0, 0, 0, 0];
      this.stencilSide = [0, 1].map(() => ({ func: 519, ref: 0, mask: 0xffffffff, write: 0xffffffff, fail: 7680, zfail: 7680, zpass: 7680 }));
      this.unpack = { alignment: 4, flip: false, premultiply: false, rowLength: 0, skipRows: 0, skipPixels: 0, imageHeight: 0, skipImages: 0, convert: 37444 }; this.pack = { alignment: 4, rowLength: 0, skipRows: 0, skipPixels: 0 };
      this.buffers = new Map(); this.indexed = { 35345: [], 35982: [] }; this.defaultVao = newVao(); this.vao = this.defaultVao; this.values = Array.from({ length: ATTRIBS }, () => ({ v: [0, 0, 0, 1], kind: 'f' }));
      this.unit = 0; this.units = Array.from({ length: UNITS }, () => ({ 3553: null, 34067: null, 32879: null, 35866: null, sampler: null }));
      this.program = null; this.draw = null; this.read = null; this.renderbuffer = null; this.queries = new Map(); this.defaultFeedback = { active: false, paused: false, buffers: [] }; this.feedback = this.defaultFeedback; this.drawBuffers = [1029]; this.readBuffer = 1029;
      this.resize();
    }
    fail(code, message) { if (!this.error) this.error = code; if (message && (this.told = (this.told || 0) + 1) <= 16) platform.warn('WebGL: ' + message); return null; }
    resize() {
      if (this.screen && this.screen.w === this.canvas.width && this.screen.h === this.canvas.height) { native_restore(this); return; }
      let w = Math.max(1, Math.min(this.canvas.width, MAX_SIZE)), h = Math.max(1, Math.min(this.canvas.height, MAX_SIZE)); while (w * h > 1.6e7) { w = Math.max(1, w >> 1); h = Math.max(1, h >> 1); } const samples = this.attributes.antialias && w * h <= 4e6 ? 4 : 1;
      const color = makeImage(this.attributes.alpha ? COLOR : OPAQUE, w, h, 1, samples), depth = makeImage(DEPTH_INFO, w, h, 1, samples);
      if (!color || !depth) { this.lost = true; return; }
      depth.data.fill(1); this.screen = { w, h, colors: [color], depth: this.attributes.depth ? depth : null, stencil: this.attributes.stencil ? depth : null, samples };
      this.viewport = this.viewport && this.sized ? this.viewport : [0, 0, w, h]; this.scissor = this.scissor && this.sized ? this.scissor : [0, 0, w, h]; this.sized = true; this.dirty = true;
    }
    // What is drawn to: the pictures behind the bound framebuffer, or null if it is incomplete.
    target(framebuffer = this.draw) {
      if (!framebuffer) return this.screen;
      const colors = [], f = framebuffer; let w = 0, h = 0, samples = 0, ok = true, any = false;
      const look = (a) => { if (!a) return null; const image = a.renderbuffer ? a.renderbuffer.image : a.texture.faces ? (a.texture.faces[a.face] || [])[a.level] : a.texture.levels[a.level]; if (!image) { ok = false; return null; } any = true; if (samples && samples !== image.samples) ok = false; if (w && (w !== image.w || h !== image.h) && !this.two) ok = false; w = w ? Math.min(w, image.w) : image.w; h = h ? Math.min(h, image.h) : image.h; samples = image.samples; return image; };
      const layers = []; for (let i = 0; i < 8; i++) { const a = f.colors[i], image = look(a); if (a && image && (!image.info.draw || image.info.kind === 'f' && !image.info.srgb && !this.floatTargets())) ok = false; colors[i] = image; layers[i] = a ? a.layer | 0 : 0; }
      const depth = look(f.depth), stencil = look(f.stencil); if (depth && depth.info.kind !== 'd' || stencil && !stencil.stencil) ok = false;
      if (!ok || !any) return null; return { w, h, colors, layers, depth: depth && depth.info.kind === 'd' ? depth : null, stencil: stencil && stencil.stencil ? stencil : null, samples, layerDepth: f.depth ? f.depth.layer | 0 : 0 };
    }
    floatTargets() { return this.two ? this.extensions.has('EXT_color_buffer_float') || this.extensions.has('EXT_color_buffer_half_float') : this.extensions.has('WEBGL_color_buffer_float') || this.extensions.has('EXT_color_buffer_half_float') || this.extensions.has('OES_texture_float') || this.extensions.has('OES_texture_half_float'); }
    status(framebuffer) { if (!framebuffer) return 36053; const f = framebuffer; if (!f.colors.some(Boolean) && !f.depth && !f.stencil) return 36055; return this.target(framebuffer) ? 36053 : 36054; }
    bounds(target) { let x0 = 0, y0 = 0, x1 = target.w, y1 = target.h; if (this.state.scissor) { const [x, y, w, h] = this.scissor; x0 = Math.max(x0, x); y0 = Math.max(y0, y); x1 = Math.min(x1, x + w); y1 = Math.min(y1, y + h); } return [x0, y0, x1, y1]; }
    clear(bits) {
      const target = this.target(); if (!target) return this.fail(1286, 'clear: the framebuffer is incomplete');
      if (this.state.discard) return null; if (!this.draw) this.dirty = true;
      if (bits & 16384) target.colors.forEach((image, i) => { if (image && this.drawsTo(i)) this.fillColor(target, i, this.clearColor); });
      if (bits & 256 && target.depth && this.depthMask) this.fillDepth(target, clamp01(this.clearDepth));
      if (bits & 1024 && target.stencil) this.fillStencil(target, this.clearStencil); return null;
    }
    drawsTo(i) { if (!this.draw) return i === 0 && this.drawBuffers[0] !== 0; const b = this.draw.drawBuffers[i]; return b !== undefined && b !== 0; }
    fillColor(target, i, color) {
      const image = target.colors[i], [x0, y0, x1, y1] = this.bounds(target), s = image.samples, data = image.data, u8 = image.info.kind === 'u8', mask = this.colorMask, sheet = (target.layers ? target.layers[i] : 0) * image.w * image.h;
      const v = color.map((c) => u8 ? Math.round(clamp01(c) * 255) : image.info.srgb ? clamp01(c) : c); if (!image.info.channels.includes('a')) v[3] = u8 ? 255 : 1;
      for (let y = y0; y < y1; y++) { let at = (sheet + y * image.w + x0) * s * 4; const end = (sheet + y * image.w + x1) * s * 4; for (; at < end; at += 4) { if (mask[0]) data[at] = v[0]; if (mask[1]) data[at + 1] = v[1]; if (mask[2]) data[at + 2] = v[2]; if (mask[3]) data[at + 3] = v[3]; } }
    }
    fillDepth(target, value) { const image = target.depth, [x0, y0, x1, y1] = this.bounds(target), s = image.samples, sheet = (target.layerDepth | 0) * image.w * image.h; for (let y = y0; y < y1; y++) image.data.fill(value, (sheet + y * image.w + x0) * s, (sheet + y * image.w + x1) * s); }
    fillStencil(target, value) { const image = target.stencil, [x0, y0, x1, y1] = this.bounds(target), s = image.samples, w = this.stencilSide[0].write & 255; for (let y = y0; y < y1; y++) for (let at = (y * image.w + x0) * s; at < (y * image.w + x1) * s; at++) image.stencil[at] = image.stencil[at] & ~w | value & w; }

    // ---- Samplers ----
    resolve(unit, type) {
      const slot = this.units[unit]; if (!slot) return NO_TEXTURE;
      const texture = slot[{ '2D': 3553, Cube: 34067, '3D': 32879, '2DArray': 35866 }[type.shape]]; if (!texture) return NO_TEXTURE;
      const p = slot.sampler ? slot.sampler.params : texture.params, key = slot.sampler ? slot.sampler.version : -1;
      if (texture.resolved && texture.resolved.version === texture.version && texture.resolved.key === key && texture.resolved.sampler === slot.sampler && texture.resolved.shadow === !!type.shadow) return texture.resolved;
      const base = texture.immutable ? Math.min(texture.params.base, texture.immutable - 1) : texture.params.base, cube = texture.target === 34067, levels = cube ? texture.faces[0] : texture.levels, first = levels && levels[base];
      const result = new Sampled(texture, key, slot.sampler, !!type.shadow); texture.resolved = result; if (!first) return result;
      const mips = p.min >= 9984, size = Math.max(first.w, first.h, texture.target === 32879 ? first.d : 1); let max = base + Math.floor(Math.log2(size)); max = Math.min(max, texture.immutable ? texture.immutable - 1 : 1000, texture.params.max);
      let whole = !cube || [0, 1, 2, 3, 4, 5].every((f) => texture.faces[f][base] && texture.faces[f][base].w === first.w && first.w === first.h);
      if (mips) for (let l = base; l <= max && whole; l++) for (const set of cube ? texture.faces : [levels]) { const image = set[l]; if (!image || image.w !== Math.max(1, first.w >> l - base) || image.h !== Math.max(1, first.h >> l - base) || image.info !== first.info) whole = false; }
      const linear = p.mag === 9729 || !(p.min === 9728 || p.min === 9984), compare = type.shadow && p.compareMode === 34894 ? p.compareFunc : 0;
      const halves = first.info.kind === 'f' && !first.info.filter && !this.extensions.has('OES_texture_float_linear');
      if (linear && (first.info.kind === 'i' || first.info.kind === 'u' || first.info.kind === 'd' && !compare && this.two || halves && this.two)) whole = false;
      const npot = (n) => (n & n - 1) !== 0; if (!this.two && (npot(first.w) || npot(first.h)) && (mips || p.wrapS !== 33071 || p.wrapT !== 33071)) whole = false;
      if (!whole) return result;
      const needsLevel = mips || (p.mag === 9729) !== (p.min === 9729);
      return Object.assign(result, { bytes: type.shape === '2D' && !needsLevel && first.info.kind === 'u8' ? first.data : null, ok: true, shape: { '2D': 0, Cube: 1, '3D': 2, '2DArray': 3 }[type.shape], base, max, levels, faces: texture.faces, w: first.w, h: first.h, d: first.d, wrapS: cube ? 33071 : p.wrapS, wrapT: cube ? 33071 : p.wrapT, wrapR: p.wrapR, magLinear: p.mag === 9729, minLinear: p.min === 9729 || p.min === 9985 || p.min === 9987, mips: !mips ? 0 : p.min === 9984 || p.min === 9985 ? 1 : 2, minLod: p.minLod, maxLod: p.maxLod, compare, needsLevel, magSwitch: p.mag === 9729 && (p.min === 9984 || p.min === 9986) ? 0.5 : 0 });
    }

    // ---- Drawing ----
    drawArrays(mode, first, count, instances, name) {
      if (first < 0 || count < 0 || instances < 0) return this.fail(1281, `${name}: negative count`);
      return this.drawWith(mode, count, instances, name, first, first + count - 1, null);
    }
    drawElements(mode, count, type, offset, instances, name) {
      if (count < 0 || offset < 0 || instances < 0) return this.fail(1281, `${name}: negative count`);
      const Type = VIEWS[type]; if (![5121, 5123].includes(type) && !(type === 5125 && (this.two || this.extensions.has('OES_element_index_uint')))) return this.fail(1280, `${name}: wrong type`);
      const buffer = this.vao.elements; if (!buffer) return this.fail(1282, `${name}: no element array buffer`); if (offset % Type.BYTES_PER_ELEMENT) return this.fail(1282, `${name}: misaligned offset`);
      if (offset + count * Type.BYTES_PER_ELEMENT > buffer.data.length) return this.fail(1282, `${name}: reaches past the buffer`);
      const all = new Type(buffer.data.buffer, offset, count); let max = -1; const restart = this.two ? Type === Uint8Array ? 255 : Type === Uint16Array ? 65535 : 4294967295 : -1; for (let i = 0; i < count; i++) { const v = all[i]; if (v > max && v !== restart) max = v; }
      return this.drawWith(mode, count, instances, name, 0, max, all, restart);
    }
    drawWith(mode, count, instances, name, first, max, indices, restart = -1) {
      if (this.lost) return null; if (mode > 6 || mode < 0) return this.fail(1280, `${name}: wrong mode`);
      const program = this.program; if (!program || !program.linked) return this.fail(1282, `${name}: no program`);
      for (const a of this.vao.attribs) if (a.enabled && !a.buffer) return this.fail(1282, `${name}: an attribute has no buffer`);
      const target = this.target(); if (!target) return this.fail(1286, `${name}: the framebuffer is incomplete`);
      if (this.loops(program)) return this.fail(1282, `${name}: a texture is read and drawn to at once`);
      if (!count || !instances || max < 0) return null;
      const L = program.linked, fetchers = [];
      for (const input of L.inputs) {
        const a = this.vao.attribs[input.location], value = this.values[input.location];
        if (!a.enabled) { fetchers.push({ input, a: null, value }); continue; }
        const buffer = a.buffer; if (!buffer) return this.fail(1282, `${name}: an attribute has no buffer`);
        const Type = VIEWS[a.type], each = PACKED.has(a.type) ? 4 : Type.BYTES_PER_ELEMENT * a.size, stride = a.stride || each, last = a.divisor ? Math.ceil(instances / a.divisor) - 1 : max;
        if (a.offset + last * stride + each > buffer.data.length) return this.fail(1282, `${name}: attribute ${input.location} reaches past its buffer`);
        const aligned = a.offset % Type.BYTES_PER_ELEMENT === 0 && stride % Type.BYTES_PER_ELEMENT === 0; if (!aligned) return this.fail(1282, `${name}: misaligned attribute`);
        const scale = a.integer || !a.normalized ? 1 : 1 / { 5120: 127, 5121: 255, 5122: 32767, 5123: 65535, 5124: 2147483647, 5125: 4294967295 }[a.type];
        fetchers.push({ input, a, view: new Type(buffer.data.buffer, a.offset, Math.floor((buffer.data.length - a.offset) / Type.BYTES_PER_ELEMENT)), step: stride / Type.BYTES_PER_ELEMENT, scale, half: a.type === 5131, packed: a.type === 33640 || a.type === 36255 ? a.type : 0, size: a.size, normalized: a.normalized });
      }
      this.prepare(program, target); if (!this.draw) this.dirty = true;
      const stride = 5 + L.varyingSize, G = L.vg, unique = indices ? max + 1 : count; if (unique > 1 << 24) return this.fail(1285, `${name}: too many vertices`);
      const size = unique * stride; if (!this.vertices || this.vertices.length < size) this.vertices = new Float64Array(Math.max(size, 4096));
      if (!this.known || this.known.length < unique) { this.known = new Int32Array(Math.max(unique, 1024)); this.stamp = 0; }
      const out = this.vertices, from = L.varyingFrom, captured = this.feedback.active && !this.feedback.paused ? this.startCapture(program) : null;
      for (let instance = 0; instance < instances; instance++) {
        if (++this.stamp > 2e9) { this.known.fill(0); this.stamp = 1; } const stamp = this.stamp;
        for (const f of fetchers) if (!f.a || f.a.divisor) this.fetchOne(f, G, f.a ? Math.floor(instance / f.a.divisor) : 0);
        const run = (index) => {
          const slot = indices ? index : index - first; if (this.known[slot] === stamp) return slot * stride; this.known[slot] = stamp;
          for (let k = 0; k < fetchers.length; k++) { const f = fetchers[k]; if (f.a && !f.a.divisor) this.fetchOne(f, G, index); }
          G[4] = 1; G[5] = index; G[6] = instance; L.vertex(); let at = slot * stride; out[at] = G[0]; out[at + 1] = G[1]; out[at + 2] = G[2]; out[at + 3] = G[3]; out[at + 4] = G[4];
          for (let k = 0; k < from.length; k++) out[at + 5 + k] = G[from[k]]; if (captured) captured.keep(slot, G); return at;
        };
        this.assemble(mode, count, (i) => indices ? indices[i] : first + i, run, restart, captured, stride);
      }
      if (captured) captured.finish(); for (const image of target.colors) if (image) image.version = (image.version | 0) + 1; return null;
    }
    // Whether a shader would read the very picture that is drawn to.
    loops(program) {
      const f = this.draw; if (!f) return false; const drawn = [...f.colors.filter((a, i) => a && this.drawsTo(i)), f.depth, f.stencil]; const L = program.linked;
      for (const s of L.samplers) { const slot = this.units[program.values[s.slot] | 0], t = slot && slot[{ '2D': 3553, Cube: 34067, '3D': 32879, '2DArray': 35866 }[s.type.shape]]; if (!t || !this.resolve(program.values[s.slot] | 0, s.type).ok) continue; for (const a of drawn) if (a && a.texture === t && (a !== f.depth && a !== f.stencil || (this.state.depth && this.depthMask || this.state.stencil)) && a.level >= t.params.base && a.level <= t.params.max && (a.level === t.params.base || t.params.min >= 9984)) return true; }
      return false;
    }
    fetchOne(f, G, index) {
      const { input, a } = f, at = input.at, n = input.n; let x = 0, y = 0, z = 0, w = 1;
      if (!a) [x, y, z, w] = f.value.v;
      else if (f.packed) { const v = f.view[index * f.step]; if (f.packed === 33640) { const k = f.normalized ? 1023 : 1; x = (v & 1023) / k; y = (v >>> 10 & 1023) / k; z = (v >>> 20 & 1023) / k; w = (v >>> 30) / (f.normalized ? 3 : 1); } else { const k = f.normalized ? 511 : 1; x = Math.max((v << 22 >> 22) / k, f.normalized ? -1 : -512); y = Math.max((v << 12 >> 22) / k, f.normalized ? -1 : -512); z = Math.max((v << 2 >> 22) / k, f.normalized ? -1 : -512); w = Math.max((v >> 30) / 1, f.normalized ? -1 : -2); } }
      else { const p = index * f.step, v = f.view, k = f.scale, s = f.size; if (f.half) { x = fromHalf(v[p]); if (s > 1) y = fromHalf(v[p + 1]); if (s > 2) z = fromHalf(v[p + 2]); if (s > 3) w = fromHalf(v[p + 3]); } else { x = v[p] * k; if (s > 1) y = v[p + 1] * k; if (s > 2) z = v[p + 2] * k; if (s > 3) w = v[p + 3] * k; } }
      G[at] = x; if (n > 1) G[at + 1] = y; if (n > 2) G[at + 2] = z; if (n > 3) G[at + 3] = w;
    }
    assemble(mode, count, index, run, restart, captured, stride) {
      const tri = (a, b, c) => { const p = run(a), q = run(b), r = run(c); if (captured) captured.take([p, q, r], stride); if (!this.state.discard) this.triangle(p, q, r); };
      const line = (a, b) => { const p = run(a), q = run(b); if (captured) captured.take([p, q], stride); if (!this.state.discard) this.line(p, q); };
      const point = (a) => { const p = run(a); if (captured) captured.take([p], stride); if (!this.state.discard) this.point(p); };
      let start = 0;
      while (start < count) {
        let end = start; if (restart >= 0) while (end < count && index(end) !== restart) end++; else end = count; const n = end - start;
        switch (mode) {
          case 0: for (let i = 0; i < n; i++) point(index(start + i)); break;
          case 1: for (let i = 0; i + 1 < n; i += 2) line(index(start + i), index(start + i + 1)); break;
          case 2: case 3: for (let i = 0; i + 1 < n; i++) line(index(start + i), index(start + i + 1)); if (mode === 2 && n > 1) line(index(end - 1), index(start)); break;
          case 4: for (let i = 0; i + 2 < n; i += 3) tri(index(start + i), index(start + i + 1), index(start + i + 2)); break;
          case 5: for (let i = 0; i + 2 < n; i++) if (i & 1) tri(index(start + i + 1), index(start + i), index(start + i + 2)); else tri(index(start + i), index(start + i + 1), index(start + i + 2)); break;
          default: for (let i = 1; i + 1 < n; i++) tri(index(start), index(start + i), index(start + i + 1));
        }
        start = end + 1;
      }
    }
    // Sets up everything that stays the same during a draw.
    prepare(program, target) {
      const L = program.linked, U = L.U; let needsLevels = false;
      for (const s of L.samplers) { const r = this.resolve(program.values[s.slot] | 0, s.type); L.S[s.slot] = r; if (r.needsLevel) needsLevels = true; }
      for (const b of L.blocks) this.loadBlock(b, U);
      L.DR[0] = this.depthRange[0]; L.DR[1] = this.depthRange[1]; L.DR[2] = this.depthRange[1] - this.depthRange[0];
      const [x0, y0, x1, y1] = this.bounds(target), [vx, vy, vw, vh] = this.viewport, d = this.state.depth && target.depth, st = this.state.stencil && target.stencil;
      const outputs = []; target.colors.forEach((image, i) => { if (image && this.drawsTo(i)) outputs.push({ image, data: image.data, at: LAYOUT.OUT + (L.version === 100 && L.single ? 0 : i * 4), u8: image.info.kind === 'u8', float: image.info.kind === 'f', srgb: image.info.srgb, alpha: image.info.channels.includes('a'), sheet: (target.layers ? target.layers[i] : 0) * image.w * image.h, w: image.w, blend: this.state.blend && (image.info.kind === 'u8' || image.info.kind === 'f') }); });
      this.job = { L, target, G: L.fg, fragment: L.fragment, quads: L.derivatives || L.samplesLevels && needsLevels, left: Math.max(x0, Math.floor(vx)), bottom: Math.max(y0, Math.floor(vy)), right: Math.min(x1, Math.ceil(vx + vw)), top: Math.min(y1, Math.ceil(vy + vh)), samples: target.samples, outputs, depth: d ? target.depth.data : null, depthW: target.depth ? target.depth.w : 0, depthSheet: target.depth ? (target.layerDepth | 0) * target.depth.w * target.depth.h : 0, depthWrite: d && this.depthMask, depthFunc: this.depthFunc, stencil: st ? target.stencil.stencil : null, early: !L.discards && !L.depthWritten, n: L.varyingSize, point: L.pointCoord };
      const n = L.varyingSize + 2; if (!this.p0 || this.p0.length < n) { this.p0 = new Float64Array(n); this.px = new Float64Array(n); this.py = new Float64Array(n); }
    }
    // ---- Clipping ----
    triangle(p, q, r) {
      const v = this.vertices; let codes = 0, all = 63;
      for (const at of [p, q, r]) { const x = v[at], y = v[at + 1], z = v[at + 2], w = v[at + 3], g = w * 16; if (!(w === w && x === x && y === y && z === z)) return; let c = 0; if (z < -w) c |= 1; if (z > w) c |= 2; if (x < -g) c |= 4; if (x > g) c |= 8; if (y < -g) c |= 16; if (y > g) c |= 32; codes |= c; all &= c; if (w <= 0) codes |= 64; }
      if (all) return;
      if (!codes) { this.fill(v, p, v, q, v, r, 0); return; }
      const stride = 5 + this.job.n; let poly = [p, q, r].map((at) => v.slice(at, at + stride));
      const planes = [[0, 0, 1, 1], [0, 0, -1, 1], [1, 0, 0, 16], [-1, 0, 0, 16], [0, 1, 0, 16], [0, -1, 0, 16], [0, 0, 0, 1]];
      for (let i = 0; i < 7 && poly.length; i++) {
        if (!(codes & 1 << i)) continue; const [a, b, c, d] = planes[i], e = i === 6 ? 1e-7 : 0, at = (t) => t[0] * a + t[1] * b + t[2] * c + t[3] * d - e, next = [];
        for (let k = 0; k < poly.length; k++) { const s = poly[k], t = poly[(k + 1) % poly.length], ds = at(s), dt = at(t); if (ds >= 0) next.push(s); if ((ds >= 0) !== (dt >= 0)) { const f = ds / (ds - dt), m = new Float64Array(stride); for (let j = 0; j < stride; j++) m[j] = s[j] + (t[j] - s[j]) * f; next.push(m); } }
        poly = next;
      }
      // The last corner decides what does not vary.
      const last = v.slice(r, r + stride); for (let k = 1; k + 1 < poly.length; k++) this.fill(poly[0], 0, poly[k], 0, poly[k + 1], 0, 0, last);
    }
    toScreen(v, at) { const w = 1 / v[at + 3], [x, y, vw, vh] = this.viewport, [n, f] = this.depthRange; return [x + (v[at] * w + 1) * vw / 2, y + (v[at + 1] * w + 1) * vh / 2, (v[at + 2] * w * (f - n) + n + f) / 2, w]; }
    line(p, q) {
      const stride = 5 + this.job.n, v = this.vertices; let a = v.slice(p, p + stride), b = v.slice(q, q + stride); const last = b;
      for (const [c, d] of [[1, 1], [-1, 1], [0, 1]]) { const f = (t) => t[2] * c + t[3] * d - (c ? 0 : 1e-7), fa = f(a), fb = f(b); if (fa < 0 && fb < 0) return; if (fa < 0 || fb < 0) { const k = fa / (fa - fb), m = new Float64Array(stride); for (let j = 0; j < stride; j++) m[j] = a[j] + (b[j] - a[j]) * k; if (fa < 0) a = m; else b = m; } }
      const s = this.toScreen(a, 0), t = this.toScreen(b, 0), dx = t[0] - s[0], dy = t[1] - s[1], length = Math.hypot(dx, dy), half = Math.max(1, Math.min(this.lineWidth, 1)) / 2; if (!(length > 0)) return;
      // A line is as thick as it is wide along its main axis, as without smoothing.
      const steep = Math.abs(dy) > Math.abs(dx), nx = steep ? half : 0, ny = steep ? 0 : half, at = (e, o, k) => ({ v: e, s: [o[0] + nx * k, o[1] + ny * k, o[2], o[3]] });
      const c = [at(a, s, -1), at(b, t, -1), at(b, t, 1), at(a, s, 1)]; this.raw(c[0], c[1], c[2], last, 1); this.raw(c[0], c[2], c[3], last, 1);
    }
    point(p) {
      const v = this.vertices, stride = 5 + this.job.n, a = v.slice(p, p + stride), w = a[3]; if (!(w > 0) || Math.abs(a[2]) > w || Math.abs(a[0]) > w || Math.abs(a[1]) > w) return;
      const s = this.toScreen(a, 0), half = Math.max(1, Math.min(a[4], 1024)) / 2, at = (x, y) => ({ v: a, s: [s[0] + x * half, s[1] + y * half, s[2], s[3]], pc: [(x + 1) / 2, (1 - y) / 2] });
      const c = [at(-1, -1), at(1, -1), at(1, 1), at(-1, 1)]; this.raw(c[0], c[1], c[2], a, 1); this.raw(c[0], c[2], c[3], a, 1);
    }
    fill(va, a, vb, b, vc, c, kind_, last) {
      const s = this.toScreen(va, a), t = this.toScreen(vb, b), u = this.toScreen(vc, c); this.raw({ v: va, at: a, s }, { v: vb, at: b, s: t }, { v: vc, at: c, s: u }, last || null, kind_);
    }
    // ---- Filling ----
    raw(a, b, c, last, kind_) {
      const job = this.job; let X0 = Math.round(a.s[0] * 256), Y0 = Math.round(a.s[1] * 256), X1 = Math.round(b.s[0] * 256), Y1 = Math.round(b.s[1] * 256), X2 = Math.round(c.s[0] * 256), Y2 = Math.round(c.s[1] * 256);
      let area = (X1 - X0) * (Y2 - Y0) - (X2 - X0) * (Y1 - Y0); if (area === 0 || area !== area) return;
      let front = true; if (!kind_) { front = area > 0 === (this.frontFace === 2305); if (this.state.cull && (this.cullMode === 1032 || this.cullMode === (front ? 1028 : 1029))) return; }
      const flatFrom = last || c.v, flatAt = last ? 0 : c.at; if (area < 0) { const d = b; b = c; c = d; let m = X1; X1 = X2; X2 = m; m = Y1; Y1 = Y2; Y2 = m; area = -area; }
      const multi = job.samples === 4, reach = multi ? 96 : 0;
      const x0 = Math.max(job.left, Math.floor((Math.min(X0, X1, X2) - reach - 128) / 256)), x1 = Math.min(job.right - 1, Math.ceil((Math.max(X0, X1, X2) + reach - 128) / 256)), y0 = Math.max(job.bottom, Math.floor((Math.min(Y0, Y1, Y2) - reach - 128) / 256)), y1 = Math.min(job.top - 1, Math.ceil((Math.max(Y0, Y1, Y2) + reach - 128) / 256)); if (x0 > x1 || y0 > y1) return;
      // Edges: positive inside, with the left and top ones owning what lies exactly on them.
      const A0 = Y0 - Y1, B0 = X1 - X0, A1 = Y1 - Y2, B1 = X2 - X1, A2 = Y2 - Y0, B2 = X0 - X2, own = (A, B) => A > 0 || A === 0 && B < 0 ? 0 : -1;
      const C0 = -A0 * X0 - B0 * Y0 + own(A0, B0), C1 = -A1 * X1 - B1 * Y1 + own(A1, B1), C2 = -A2 * X2 - B2 * Y2 + own(A2, B2);
      // Planes for everything that varies, in pixels from the first corner.
      const ox = X0 / 256, oy = Y0 / 256, ux = (X1 - X0) / 256, uy = (Y1 - Y0) / 256, wx = (X2 - X0) / 256, wy = (Y2 - Y0) / 256, k = 1 / (ux * wy - wx * uy), slopeX = (d1, d2) => (d1 * wy - d2 * uy) * k, slopeY = (d1, d2) => (d2 * ux - d1 * wx) * k;
      let z0 = a.s[2]; const zx = slopeX(b.s[2] - z0, c.s[2] - z0), zy = slopeY(b.s[2] - z0, c.s[2] - z0), i0 = a.s[3], ix = slopeX(b.s[3] - i0, c.s[3] - i0), iy = slopeY(b.s[3] - i0, c.s[3] - i0);
      if (this.state.offset && !kind_) z0 += Math.max(Math.abs(zx), Math.abs(zy)) * this.offset[0] + this.offset[1] * 5.960464477539063e-8;
      const { n, G, L } = job, to = L.varyingTo, flat = L.varyingFlat, p0 = this.p0, px = this.px, py = this.py, aa = (a.at | 0) + 5, ba = (b.at | 0) + 5, ca = (c.at | 0) + 5;
      for (let i = 0; i < n; i++) { if (flat[i]) { G[to[i]] = flatFrom[flatAt + 5 + i]; continue; } const va = a.v[aa + i] * a.s[3], d1 = b.v[ba + i] * b.s[3] - va, d2 = c.v[ca + i] * c.s[3] - va; p0[i] = va; px[i] = slopeX(d1, d2); py[i] = slopeY(d1, d2); }
      const pointed = !!a.pc && job.point; if (pointed) for (let i = 0; i < 2; i++) { const d1 = b.pc[i] - a.pc[i], d2 = c.pc[i] - a.pc[i]; p0[n + i] = a.pc[i]; px[n + i] = slopeX(d1, d2); py[n + i] = slopeY(d1, d2); }
      G[4] = +front;
      const prep = (x, y) => {
        const dx = x + 0.5 - ox, dy = y + 0.5 - oy, iw = i0 + ix * dx + iy * dy, w = 1 / iw; for (let i = 0; i < n; i++) if (!flat[i]) G[to[i]] = (p0[i] + px[i] * dx + py[i] * dy) * w;
        if (pointed) { G[5] = p0[n] + px[n] * dx + py[n] * dy; G[6] = p0[n + 1] + px[n + 1] * dx + py[n + 1] * dy; } G[0] = x + 0.5; G[1] = y + 0.5; G[2] = z0 + zx * dx + zy * dy; G[3] = iw;
      };
      const cover = (x, y) => {
        const X = x * 256 + 128, Y = y * 256 + 128; if (!multi) return A0 * X + B0 * Y + C0 >= 0 && A1 * X + B1 * Y + C1 >= 0 && A2 * X + B2 * Y + C2 >= 0 ? 1 : 0;
        let mask = 0; for (let s = 0; s < 4; s++) { const sx = X + SAMPLE_X[s], sy = Y + SAMPLE_Y[s]; if (A0 * sx + B0 * sy + C0 >= 0 && A1 * sx + B1 * sy + C1 >= 0 && A2 * sx + B2 * sy + C2 >= 0) mask |= 1 << s; } return mask;
      };
      // Where on a row the triangle can be, give or take a sample.
      const span = (y) => {
        const Y = y * 256 + 128; let l = x0, r = x1;
        for (let e = 0; e < 3; e++) { const A = e === 0 ? A0 : e === 1 ? A1 : A2, B = e === 0 ? B0 : e === 1 ? B1 : B2, C = e === 0 ? C0 : e === 1 ? C1 : C2, v = B * Y + C + (Math.abs(A) + Math.abs(B)) * reach; if (A > 0) l = Math.max(l, Math.ceil((-v / A - 128) / 256)); else if (A < 0) r = Math.min(r, Math.floor((-v / A - 128) / 256)); else if (v < 0) return false; }
        spanL = l; spanR = r; return l <= r;
      };
      let spanL = 0, spanR = 0;
      const { fragment, early } = job, shade = (x, y, mask) => {
        const dx = x + 0.5 - ox, dy = y + 0.5 - oy, z = z0 + zx * dx + zy * dy;
        if (early) { mask = this.test(x, y, mask, z, zx, zy, front, false); if (!mask) return; }
        prep(x, y); G[LAYOUT.DISCARD] = 0; quad.at = 0; if (L.depthWritten) G[7] = G[2]; fragment();
        if (!early) { if (G[LAYOUT.DISCARD] !== 0) return; mask = this.test(x, y, mask, L.depthWritten ? clamp01(G[7]) : z, L.depthWritten ? 0 : zx, L.depthWritten ? 0 : zy, front, true); if (!mask) return; }
        this.passed = true; this.write(x, y, mask, G);
      };
      if (!job.quads) { for (let y = y0; y <= y1; y++) if (span(y)) for (let x = spanL, e = spanR; x <= e; x++) { const mask = cover(x, y); if (mask) shade(x, y, mask); } return; }
      quad.on = true;
      for (let y = y0 & ~1; y <= y1; y += 2) {
        let l = Infinity, r = -1; for (let i = 0; i < 2; i++) if (y + i >= y0 && y + i <= y1 && span(y + i)) { l = Math.min(l, spanL); r = Math.max(r, spanR); }
        for (let x = l & ~1; x <= r; x += 2) {
          let any = 0; for (let i = 0; i < 4; i++) { const X = x + (i & 1), Y = y + (i >> 1), m = X >= x0 && X <= x1 && Y >= y0 && Y <= y1 ? cover(X, Y) : 0; masks[i] = m; any |= m; } if (!any) continue;
          quad.recording = true; for (let i = 0; i < 4; i++) { quad.lane = i; quad.at = 0; prep(x + (i & 1), y + (i >> 1)); fragment(); } quad.recording = false;
          for (let i = 0; i < 4; i++) if (masks[i]) { quad.lane = i; shade(x + (i & 1), y + (i >> 1), masks[i]); }
        }
      }
      quad.on = false;
    }
    // Stencil and depth: returns the samples that pass.
    test(x, y, mask, z, zx, zy, front) {
      const job = this.job, { depth, stencil, samples } = job; if (!depth && !stencil) return mask;
      const at = (job.depthSheet + y * job.depthW + x) * samples, sat = stencil ? (y * job.target.stencil.w + x) * samples : 0, side = stencil ? this.stencilSide[front ? 0 : 1] : null; let passed = 0;
      for (let s = 0; s < samples; s++) {
        if (!(mask & 1 << s)) continue;
        if (stencil) { const old = stencil[sat + s]; if (!compares(side.func, side.ref & side.mask & 255, old & side.mask & 255)) { this.stencilOp(stencil, sat + s, side.fail, side); continue; } }
        let ok = true, v = 0; if (depth) { v = Math.fround(clamp01(samples === 4 ? z + (zx * SAMPLE_X[s] + zy * SAMPLE_Y[s]) / 256 : z)); ok = compares(job.depthFunc, v, depth[at + s]); if (ok && job.depthWrite) depth[at + s] = v; }
        if (stencil) this.stencilOp(stencil, sat + s, ok ? side.zpass : side.zfail, side); if (ok) passed |= 1 << s;
      }
      return passed;
    }
    stencilOp(data, at, op, side) { if (op === 7680) return; const old = data[at]; let v = old; if (op === 0) v = 0; else if (op === 7681) v = side.ref; else if (op === 7682) v = Math.min(255, old + 1); else if (op === 7683) v = Math.max(0, old - 1); else if (op === 5386) v = ~old; else if (op === 34055) v = old + 1; else if (op === 34056) v = old - 1; data[at] = old & ~side.write | v & side.write & 255; }
    write(x, y, mask, G) {
      const { outputs, samples } = this.job, cm = this.colorMask, plain = cm[0] && cm[1] && cm[2] && cm[3];
      for (let o = 0; o < outputs.length; o++) {
        const out = outputs[o], data = out.data, g = out.at; let at = (out.sheet + y * out.w + x) * samples * 4, r = G[g], gr = G[g + 1], b = G[g + 2], a = G[g + 3];
        if (out.u8) { r = clamp01(r); gr = clamp01(gr); b = clamp01(b); a = clamp01(a); } else if (out.srgb) { r = clamp01(r); gr = clamp01(gr); b = clamp01(b); a = clamp01(a); }
        for (let s = 0; s < samples; s++, at += 4) {
          if (!(mask & 1 << s)) continue; let R0 = r, G0 = gr, B0 = b, A0 = a;
          if (out.blend) { const k = out.u8 ? 1 / 255 : 1; this.mix(out.u8, r, gr, b, a, data[at] * k, data[at + 1] * k, data[at + 2] * k, data[at + 3] * k); R0 = M[0]; G0 = M[1]; B0 = M[2]; A0 = M[3]; if (out.u8) { R0 = clamp01(R0); G0 = clamp01(G0); B0 = clamp01(B0); A0 = clamp01(A0); } }
          if (out.u8) { R0 = R0 * 255 + 0.5; G0 = G0 * 255 + 0.5; B0 = B0 * 255 + 0.5; A0 = A0 * 255 + 0.5; }
          if (plain) { data[at] = R0; data[at + 1] = G0; data[at + 2] = B0; if (out.alpha) data[at + 3] = A0; } else { if (cm[0]) data[at] = R0; if (cm[1]) data[at + 1] = G0; if (cm[2]) data[at + 2] = B0; if (cm[3] && out.alpha) data[at + 3] = A0; }
        }
      }
    }
    mix(limited, sr, sg, sb, sa, dr, dg, db, da) {
      const [f0, f1, f2, f3] = this.blendFunc, [e0, e1] = this.blendEq, c = limited ? this.blendColor.map(clamp01) : this.blendColor;
      if (f0 === 1 && f1 === 771 && f2 === 1 && f3 === 771 && e0 === 32774 && e1 === 32774) { const k = 1 - sa; M[0] = sr + dr * k; M[1] = sg + dg * k; M[2] = sb + db * k; M[3] = sa + da * k; return; }
      const factor = (f, s, d, cc) => { switch (f) { case 0: return 0; case 1: return 1; case 768: return s; case 769: return 1 - s; case 770: return sa; case 771: return 1 - sa; case 772: return da; case 773: return 1 - da; case 774: return d; case 775: return 1 - d; case 776: return Math.min(sa, 1 - da); case 32769: return cc; case 32770: return 1 - cc; case 32771: return c[3]; case 32772: return 1 - c[3]; default: return 1; } };
      const one = (e, s, d, fs, fd, cc) => e === 32775 ? Math.min(s, d) : e === 32776 ? Math.max(s, d) : e === 32778 ? s * factor(fs, s, d, cc) - d * factor(fd, s, d, cc) : e === 32779 ? d * factor(fd, s, d, cc) - s * factor(fs, s, d, cc) : s * factor(fs, s, d, cc) + d * factor(fd, s, d, cc);
      M[0] = one(e0, sr, dr, f0, f1, c[0]); M[1] = one(e0, sg, dg, f0, f1, c[1]); M[2] = one(e0, sb, db, f0, f1, c[2]);
      const alpha = (f) => f === 776 ? 1 : factor(f, sa, da, c[3]); M[3] = e1 === 32775 ? Math.min(sa, da) : e1 === 32776 ? Math.max(sa, da) : e1 === 32778 ? sa * alpha(f2) - da * alpha(f3) : e1 === 32779 ? da * alpha(f3) - sa * alpha(f2) : sa * alpha(f2) + da * alpha(f3);
    }
    // ---- Pictures in and out ----
    // The average of each pixel's samples.
    resolved(image, layer = 0) {
      const { w, h, samples, data } = image, n = image.n, sheet = layer * w * h; if (samples === 1) return data.subarray(sheet * n, (sheet + w * h) * n);
      const out = new data.constructor(w * h * n); if (n === 1) { for (let i = 0; i < w * h; i++) out[i] = data[i * samples]; return out; }
      if (image.info.kind === 'i' || image.info.kind === 'u') { for (let i = 0; i < w * h; i++) for (let c = 0; c < 4; c++) out[i * 4 + c] = data[i * 16 + c]; return out; }
      const round = image.info.kind === 'u8' ? 2 : 0; for (let i = 0, p = 0; i < w * h * 4; i += 4, p += 16) for (let c = 0; c < 4; c++) { const sum = data[p + c] + data[p + 4 + c] + data[p + 8 + c] + data[p + 12 + c]; out[i + c] = round ? sum + 2 >> 2 : sum / 4; } return out;
    }
    // The drawing buffer as a page shows it: top row first, colours not multiplied by opacity.
    present() {
      const image = this.screen.colors[0], data = this.resolved(image), { w, h } = image, out = new Uint8Array(w * h * 4), premultiplied = this.attributes.premultipliedAlpha;
      for (let y = 0; y < h; y++) { let p = (h - 1 - y) * w * 4, q = y * w * 4; for (let x = 0; x < w; x++, p += 4, q += 4) { const a = data[p + 3]; if (premultiplied && a < 255) { if (a) { const k = 255 / a; out[q] = Math.min(255, data[p] * k + 0.5); out[q + 1] = Math.min(255, data[p + 1] * k + 0.5); out[q + 2] = Math.min(255, data[p + 2] * k + 0.5); } } else { out[q] = data[p]; out[q + 1] = data[p + 1]; out[q + 2] = data[p + 2]; } out[q + 3] = a; } }
      return out;
    }
    afterPresent() { if (this.attributes.preserveDrawingBuffer) return; const s = this.screen; s.colors[0].data.fill(0); if (!this.attributes.alpha) for (let i = 3; i < s.colors[0].data.length; i += 4) s.colors[0].data[i] = 255; if (s.depth) s.depth.data.fill(1); if (s.stencil) s.stencil.stencil.fill(0); }
    readPixels(x, y, w, h, format_, type, view, offset) {
      const target = this.target(this.read); if (!target) return this.fail(1286, 'readPixels: the framebuffer is incomplete');
      const index = this.read ? this.read.readBuffer - 36064 : 0, image = this.read ? target.colors[index] : target.colors[0]; if (!image) return this.fail(1282, 'readPixels: nothing to read');
      const data = this.resolved(image, target.layers ? target.layers[index] : 0), n = channelsOf(format_), p = this.pack, rowLength = p.rowLength || w, size = view.BYTES_PER_ELEMENT * (PACKED.has(type) ? 1 : n), rowBytes = Math.ceil(rowLength * size / p.alignment) * p.alignment, row = rowBytes / view.BYTES_PER_ELEMENT, start = offset + (p.skipRows * row) + p.skipPixels * (PACKED.has(type) ? 1 : n);
      if (h > 0 && w > 0 && start + (h - 1) * row + w * (PACKED.has(type) ? 1 : n) > view.length) return this.fail(1282, 'readPixels: the buffer is too small');
      const k = image.scale, px = [0, 0, 0, 0], integer = format_ === 36249 || format_ === 33320 || format_ === 36244, srgb = image.info.srgb;
      for (let j = 0; j < h; j++) for (let i = 0; i < w; i++) {
        const X = x + i, Y = y + j; if (X < 0 || Y < 0 || X >= image.w || Y >= image.h) continue; const s = (Y * image.w + X) * 4; let at = start + j * row + i * (PACKED.has(type) ? 1 : n);
        for (let c = 0; c < 4; c++) px[c] = data[s + c] * k; if (srgb) for (let c = 0; c < 3; c++) px[c] = toSrgb(px[c]);
        if (type === 5121 && !integer) { if (n === 1) view[at] = (format_ === 6406 ? px[3] : px[0]) * 255 + 0.5; else for (let c = 0; c < n; c++) view[at + c] = Math.round(clamp01(px[c]) * 255); }
        else if (type === 5131 || type === 36193) for (let c = 0; c < n; c++) view[at + c] = toHalf(px[c]);
        else if (type === 33635) view[at] = Math.round(clamp01(px[0]) * 31) << 11 | Math.round(clamp01(px[1]) * 63) << 5 | Math.round(clamp01(px[2]) * 31); else if (type === 32819) view[at] = Math.round(clamp01(px[0]) * 15) << 12 | Math.round(clamp01(px[1]) * 15) << 8 | Math.round(clamp01(px[2]) * 15) << 4 | Math.round(clamp01(px[3]) * 15); else if (type === 32820) view[at] = Math.round(clamp01(px[0]) * 31) << 11 | Math.round(clamp01(px[1]) * 31) << 6 | Math.round(clamp01(px[2]) * 31) << 1 | Math.round(px[3]);
        else if (type === 33640) view[at] = (Math.round(clamp01(px[3]) * 3) << 30 | Math.round(clamp01(px[2]) * 1023) << 20 | Math.round(clamp01(px[1]) * 1023) << 10 | Math.round(clamp01(px[0]) * 1023)) >>> 0;
        else for (let c = 0; c < n; c++) view[at + c] = px[c];
      }
      return null;
    }
    // Copies what a script hands over into part of an image.
    upload(image, x, y, z, w, h, d, format_, type, view, offset, flip, premultiply) {
      const n = PACKED.has(type) ? 1 : type === 36269 ? 2 : channelsOf(format_), p = this.unpack, rowLength = p.rowLength || w, bytes = rowLength * n * view.BYTES_PER_ELEMENT, row = Math.ceil(bytes / p.alignment) * p.alignment / view.BYTES_PER_ELEMENT, sheet = (p.imageHeight || h) * row, start = offset + p.skipImages * sheet + p.skipRows * row + p.skipPixels * n;
      if (w && h && d && start + (d - 1) * sheet + (h - 1) * row + w * n > view.length) return false;
      const px = [0, 0, 0, 1], integer = image.info.kind === 'i' || image.info.kind === 'u', same_ = image.info.kind === 'u8' && type === 5121 && format_ === 6408 && image.info.channels === 'rgba' && !premultiply;
      for (let k = 0; k < d; k++) for (let j = 0; j < h; j++) {
        const from = start + k * sheet + (flip ? h - 1 - j : j) * row, to = ((z + k) * image.h + y + j) * image.w + x;
        if (same_) { image.data.set(view.subarray(from, from + w * 4), to * 4); continue; }
        for (let i = 0; i < w; i++) { px[0] = px[1] = px[2] = 0; px[3] = 1; unpack(view, from + i * n, format_, type, integer, px); if (premultiply && !integer) { const a = format_ === 6410 ? px[1] : px[3]; px[0] *= a; if (format_ !== 6410) px[1] *= a; px[2] *= a; } put(image, to + i, px, format_); }
      }
      return true;
    }
    // ---- Uniform blocks ----
    loadBlock(block, U) {
      const binding = this.indexed[35345][block.owner.blockBindings[block.index] || 0]; if (!binding || !binding.buffer) return; const { buffer, offset, size } = binding, from = new DataView(buffer.data.buffer, offset, Math.min(size ?? Infinity, buffer.data.length - offset));
      for (const m of block.fields) { if (m.offset + 4 > from.byteLength) continue; U[m.slot] = m.base === 'f' ? from.getFloat32(m.offset, true) : m.base === 'u' ? from.getUint32(m.offset, true) : from.getInt32(m.offset, true); if (m.base === 'b') U[m.slot] = +(U[m.slot] !== 0); }
    }
    startCapture(program) {
      const L = program.linked, wanted = L.feedback, kept = new Map(), writers = []; const separate = program.feedbackMode === 35981, buffers = this.feedback.buffers; let at = this.feedback.at; let stride = 0; for (const w of wanted) { w.offset = separate ? 0 : stride; stride += w.n; }
      const views = buffers.map((b) => b && b.buffer ? { f: new Float32Array(b.buffer.data.buffer, b.offset, Math.floor((b.size ?? b.buffer.data.length - b.offset) / 4)), b: b.buffer } : null).map((v) => v && { f: v.f, i: new Int32Array(v.f.buffer, v.f.byteOffset, v.f.length), b: v.b });
      const store = (slot) => { const values = kept.get(slot); let k = 0; wanted.forEach((w, i) => { const v = views[separate ? i : 0]; for (let c = 0; c < w.n; c++, k++) { if (!v) continue; const p = separate ? at * w.n + c : at * stride + w.offset + c; if (p < v.f.length) if (w.base === 'f') v.f[p] = values[k]; else v.i[p] = values[k]; } }); at++; };
      void writers; return { keep: (slot, G) => { const values = []; for (const w of wanted) for (let c = 0; c < w.n; c++) values.push(G[w.at + c]); kept.set(slot, values); }, take: (ats, vs) => { for (const p of ats) store(p / vs); this.feedback.written++; }, finish: () => { this.feedback.at = at; for (const v of views) if (v) v.b.version++; } };
    }
  }
  const M = new Float64Array(4), masks = [0, 0, 0, 0];

  // ---- Programs ----
  const TYPES = { float: 5126, vec2: 35664, vec3: 35665, vec4: 35666, int: 5124, ivec2: 35667, ivec3: 35668, ivec4: 35669, uint: 5125, uvec2: 36294, uvec3: 36295, uvec4: 36296, bool: 35670, bvec2: 35671, bvec3: 35672, bvec4: 35673, mat2: 35674, mat3: 35675, mat4: 35676, mat2x3: 35685, mat2x4: 35686, mat3x2: 35687, mat3x4: 35688, mat4x2: 35689, mat4x3: 35690, sampler2D: 35678, samplerCube: 35680, sampler3D: 35679, sampler2DArray: 36289, sampler2DShadow: 35682, samplerCubeShadow: 36293, sampler2DArrayShadow: 36292, isampler2D: 36298, isampler3D: 36299, isamplerCube: 36300, isampler2DArray: 36303, usampler2D: 36306, usampler3D: 36307, usamplerCube: 36308, usampler2DArray: 36311 };
  // Every single uniform behind a declaration, as scripts name them.
  const spread = (name, type, slot, out) => { if (type.k === 'struct') { for (const f of type.fields) { spread(`${name}.${f.name}`, f.type, slot, out); slot += f.type.n; } } else if (type.k === 'array' && (type.of.k === 'struct' || type.of.k === 'array')) for (let i = 0; i < type.len; i++) spread(`${name}[${i}]`, type.of, slot + i * type.of.n, out); else { const of = type.k === 'array' ? type.of : type; out.push({ name, type: of, size: type.k === 'array' ? type.len : 1, array: type.k === 'array', slot }); } };
  // Where std140 keeps each number.
  const place140 = (type, offset, rowMajor, name, slot, fields, infos) => {
    const up = (n, a) => Math.ceil(n / a) * a;
    if (type.k === 'scalar' || type.k === 'vec') { const a = type.n === 1 ? 4 : type.n === 2 ? 8 : 16; offset = up(offset, a); infos.push({ name, type, size: 1, offset, arrayStride: -1, matrixStride: -1, rowMajor: false }); for (let i = 0; i < type.n; i++) fields.push({ slot: slot + i, offset: offset + i * 4, base: type.base }); return offset + type.n * 4; }
    if (type.k === 'mat') { offset = up(offset, 16); const vectors = rowMajor ? type.r : type.c; infos.push({ name, type, size: 1, offset, arrayStride: -1, matrixStride: 16, rowMajor }); for (let c = 0; c < type.c; c++) for (let r = 0; r < type.r; r++) fields.push({ slot: slot + c * type.r + r, offset: offset + (rowMajor ? r * 16 + c * 4 : c * 16 + r * 4), base: 'f' }); return offset + vectors * 16; }
    if (type.k === 'array') { offset = up(offset, 16); const start = infos.length; let at = offset, stride = 0; for (let i = 0; i < type.len; i++) { const end = up(place140(type.of, at, rowMajor, `${name}[${i}]`, slot + i * type.of.n, fields, infos), 16); if (!i) stride = end - at; at = end; } if (type.of.k !== 'struct' && type.of.k !== 'array') { const first = infos[start]; infos.splice(start); infos.push({ ...first, name, size: type.len, array: true, arrayStride: stride }); } return at; }
    offset = up(offset, 16); let at = offset; for (const f of type.fields) { at = place140(f.type, at, f.rowMajor ?? rowMajor, `${name}.${f.name}`, slot, fields, infos); slot += f.type.n; } return up(at, 16);
  };
  const build = (program, core) => {
    const fail = (log) => { program.ok = false; program.log = log; program.linked = null; };
    const v = program.shaders.find((s) => s.type === 35633), f = program.shaders.find((s) => s.type === 35632); if (!v || !f) return fail('Missing shaders.'); if (!v.result || !v.result.ok || !f.result || !f.result.ok) return fail('A shader is not compiled.');
    const r = glsl.link(v.result, f.result); if (!r.ok) return fail(r.log);
    const U = new Float64Array(Math.max(r.slots, 1)), S = [], vg = new Float64Array(r.v.g + 16), fg = new Float64Array(r.f.g + 16), DR = new Float64Array(3), names = Object.keys(H);
    const start = (code, G) => new Function('U', 'S', 'G', 'R', 'DR', 'H', `'use strict';const {${names.join(',')}}=H;\n${code}`)(U, S, G, R, DR, H);
    const L = { U, S, vg, fg, DR, version: r.v.version, varyingSize: r.varyingSize, varyingFrom: [], varyingTo: [], varyingFlat: [], inputs: [], attributes: [], uniforms: [], samplers: [], blocks: [], feedback: [], derivatives: r.f.derivatives, samplesLevels: !!r.f.samplesLevels, discards: r.f.discards, depthWritten: r.f.depthWritten, pointCoord: r.used.has('gl_PointCoord'), single: !r.used.has('gl_FragData') };
    try { L.vertex = start(r.vs, vg); L.fragment = start(r.fs, fg); } catch (error) { return fail('The shader is too complex: ' + error.message); }
    if (r.varyingSize > 64) return fail('Too many varyings.');
    for (const y of r.varyings) for (let i = 0; i < y.n; i++) { L.varyingFrom.push(y.from + i); L.varyingTo.push(y.to + i); L.varyingFlat.push(y.flat); }
    const taken = new Set(), attributes = r.v.inputs.filter((i) => r.v.used.has(i.name)); const span = (i) => i.type.k === 'mat' ? i.type.c : i.type.k === 'array' ? i.type.len : 1;
    for (const i of attributes) { const bound = i.location >= 0 ? i.location : program.bound.get(i.name); if (bound !== undefined) { i.where = bound; for (let k = 0; k < span(i); k++) taken.add(bound + k); } else i.where = -1; }
    for (const i of attributes) { if (i.where < 0) { let at = 0; while (Array.from({ length: span(i) }, (_, k) => at + k).some((n) => taken.has(n))) at++; i.where = at; for (let k = 0; k < span(i); k++) taken.add(at + k); } if (i.where + span(i) > ATTRIBS) return fail('Too many attributes.'); const rows = i.type.k === 'mat' ? i.type.r : i.type.n; for (let k = 0; k < span(i); k++) L.inputs.push({ location: i.where + k, at: i.at + k * rows, n: rows, base: i.type.base }); L.attributes.push({ name: i.name, type: i.type, location: i.where }); }
    for (const u of r.uniforms.values()) {
      if (u.block) { const count = u.block.count || 1, one = u.type.k === 'array' ? u.type.of : u.type; for (let i = 0; i < count; i++) { const fields = [], infos = [], whole = { k: 'struct', fields: u.block.members, n: one.n }; const size = place140(whole, 0, false, u.block.instance ? u.block.name : '', u.slot + i * one.n, fields, infos); for (const n of infos) n.name = n.name.replace(/^\./, ''); L.blocks.push({ name: u.block.count ? `${u.block.name}[${i}]` : u.block.name, size, fields, infos, index: L.blocks.length, owner: program }); } continue; }
      if (!r.used.has(u.name)) continue; spread(u.name, u.type, u.slot, L.uniforms);
      const collect = (type, slot) => { if (type.k === 'sampler') L.samplers.push({ slot, type }); else if (type.k === 'array') for (let i = 0; i < type.len; i++) collect(type.of, slot + i * type.of.n); else if (type.k === 'struct') { for (const x of type.fields) { collect(x.type, slot); slot += x.type.n; } } }; collect(u.type, u.slot);
    }
    if (L.samplers.length > UNITS) return fail('Too many samplers.');
    for (const name of program.feedbackNames) { if (name === 'gl_Position') { L.feedback.push({ name, at: 0, n: 4, base: 'f', type: T.vec4 }); continue; } const o = r.v.outputs.find((x) => x.name === name.replace(/\[0\]$/, '')); if (!o) return fail(`Transform feedback varying '${name}' is missing.`); L.feedback.push({ name, at: o.at, n: o.type.n, base: baseAt(o.type, 0), type: o.type }); }
    L.outputs = r.f.outputs; program.values = U; program.linked = L; program.ok = true; program.log = ''; program.blockBindings = L.blocks.map(() => 0); program.version++; program.locations = new Map(); void core; return undefined;
  };

  // ---- The interface ----
  const BUFFERS = new Set([34962, 34963]), BUFFERS2 = new Set([34962, 34963, 36662, 36663, 35051, 35052, 35345, 35982]);
  const texParams = (two) => ({ min: 9986, mag: 9729, wrapS: 10497, wrapT: 10497, wrapR: 10497, minLod: -1000, maxLod: 1000, base: 0, max: 1000, compareMode: 0, compareFunc: 515, aniso: 1, two });
  const faceOf = (target) => target >= 34069 && target <= 34074 ? target - 34069 : -1;
  const CAPS = { 3042: 'blend', 2884: 'cull', 2929: 'depth', 2960: 'stencil', 3089: 'scissor', 32823: 'offset', 3024: 'dither', 35977: 'discard', 32926: 'a2c', 32928: 'coverage' };
  const num = (v) => Number(v) || 0, int = (v) => Number(v) | 0;

  const methods = {
    getContextAttributes() { return { ...this.attributes }; }, isContextLost() { return this.lost; }, flush() { }, finish() { }, getError() { if (this.told_ !== this.lost) { this.told_ = this.lost; if (this.lost) { this.error = 0; return 37442; } } const e = this.error; this.error = 0; return e; },
    getSupportedExtensions() { return Object.keys(this.two ? EXTENSIONS2 : EXTENSIONS1); },
    getExtension(name) { const table = this.two ? EXTENSIONS2 : EXTENSIONS1, key = Object.keys(table).find((k) => k.toLowerCase() === String(name).toLowerCase()); if (!key) return null; if (!this.extensions.has(key)) { const made = table[key](this) || {}; this.extensions.set(key, made); const macro = { OES_standard_derivatives: 'GL_OES_standard_derivatives', EXT_shader_texture_lod: 'GL_EXT_shader_texture_lod', EXT_frag_depth: 'GL_EXT_frag_depth', WEBGL_draw_buffers: 'GL_EXT_draw_buffers' }[key]; if (macro) this.enabled[macro] = true; } return this.extensions.get(key); },
    enable(cap) { const k = CAPS[cap]; if (k) this.state[k] = true; else this.fail(1280, 'enable: wrong capability'); }, disable(cap) { const k = CAPS[cap]; if (k) this.state[k] = false; else this.fail(1280, 'disable: wrong capability'); }, isEnabled(cap) { const k = CAPS[cap]; return k ? this.state[k] : (this.fail(1280), false); },
    clearColor(r, g, b, a) { this.clearColor = [num(r), num(g), num(b), num(a)]; }, clearDepth(d) { this.clearDepth = num(d); }, clearStencil(s) { this.clearStencil = int(s); }, clear(bits) { this.clear(bits); },
    colorMask(r, g, b, a) { this.colorMask = [!!r, !!g, !!b, !!a]; }, depthMask(v) { this.depthMask = !!v; }, depthFunc(f) { if (f >= 512 && f <= 519) this.depthFunc = f; else this.fail(1280); }, depthRange(n, f) { this.depthRange = [clamp01(n), clamp01(f)]; }, cullFace(m) { if ([1028, 1029, 1032].includes(m)) this.cullMode = m; else this.fail(1280); }, frontFace(m) { if (m === 2304 || m === 2305) this.frontFace = m; else this.fail(1280); }, lineWidth(w) { if (w > 0) this.lineWidth = w; else this.fail(1281); }, polygonOffset(f, u) { this.offset = [num(f), num(u)]; }, sampleCoverage(v, i) { this.sampleCoverage = [clamp01(v), !!i]; }, hint(t, m) { this.hint.set(t, m); },
    viewport(x, y, w, h) { if (w < 0 || h < 0) this.fail(1281); else this.viewport = [int(x), int(y), Math.min(int(w), MAX_SIZE), Math.min(int(h), MAX_SIZE)]; }, scissor(x, y, w, h) { if (w < 0 || h < 0) this.fail(1281); else this.scissor = [int(x), int(y), int(w), int(h)]; },
    blendColor(r, g, b, a) { this.blendColor = [num(r), num(g), num(b), num(a)]; if (!this.two && !this.extensions.has('WEBGL_color_buffer_float') && !this.extensions.has('EXT_color_buffer_half_float')) this.blendColor = this.blendColor.map(clamp01); }, blendEquation(e) { this.blendEq = [e, e]; }, blendEquationSeparate(a, b) { this.blendEq = [a, b]; }, blendFunc(s, d) { this.blendFunc = [s, d, s, d]; }, blendFuncSeparate(a, b, c, d) { this.blendFunc = [a, b, c, d]; },
    stencilFunc(f, r, m) { gl_side(this, 1032, (s) => { s.func = f; s.ref = int(r) & 255; s.mask = m >>> 0; }); }, stencilFuncSeparate(face, f, r, m) { gl_side(this, face, (s) => { s.func = f; s.ref = int(r) & 255; s.mask = m >>> 0; }); }, stencilMask(m) { gl_side(this, 1032, (s) => { s.write = m >>> 0; }); }, stencilMaskSeparate(face, m) { gl_side(this, face, (s) => { s.write = m >>> 0; }); }, stencilOp(a, b, c) { gl_side(this, 1032, (s) => { s.fail = a; s.zfail = b; s.zpass = c; }); }, stencilOpSeparate(face, a, b, c) { gl_side(this, face, (s) => { s.fail = a; s.zfail = b; s.zpass = c; }); },
    pixelStorei(name, v) { const u = this.unpack, p = this.pack; switch (name) { case 37440: u.flip = !!v; break; case 37441: u.premultiply = !!v; break; case 37443: u.convert = v; break; case 3317: case 3333: if (![1, 2, 4, 8].includes(v)) { this.fail(1281); break; } (name === 3317 ? u : p).alignment = v; break; case 3314: u.rowLength = v; break; case 3315: u.skipRows = v; break; case 3316: u.skipPixels = v; break; case 32878: u.imageHeight = v; break; case 32877: u.skipImages = v; break; case 3330: p.rowLength = v; break; case 3331: p.skipRows = v; break; case 3332: p.skipPixels = v; break; default: this.fail(1280); } },

    // Buffers
    createBuffer() { return make(WebGLBuffer, this, { data: new Uint8Array(0), usage: 35044, kind: 0 }); },
    deleteBuffer(o) { const b = inside(o); if (!b || b.deleted) return; b.deleted = true; for (const [k, v] of this.buffers) if (v === b) this.buffers.set(k, null); if (this.vao.elements === b) this.vao.elements = null; for (const a of this.vao.attribs) if (a.buffer === b) a.buffer = null; },
    isBuffer(o) { return o instanceof WebGLBuffer && !inside(o).deleted && inside(o).kind !== 0; },
    bindBuffer(target, o) { if (!(this.two ? BUFFERS2 : BUFFERS).has(target)) return this.fail(1280, 'bindBuffer: wrong target'); const b = inside(o); if (b && b.deleted) return this.fail(1282); if (b) { const elements = target === 34963; if (b.kind && (b.kind === 2) !== elements && ![36662, 36663].includes(target)) return this.fail(1282, 'bindBuffer: the buffer is of another kind'); if (![36662, 36663].includes(target)) b.kind = elements ? 2 : 1; else b.kind = b.kind || 1; } if (target === 34963) this.vao.elements = b; else this.buffers.set(target, b); return undefined; },
    bufferData(target, data, usage, from = 0, length = 0) { if (!(this.two ? BUFFERS2 : BUFFERS).has(target) || ![35040, 35044, 35048].includes(usage) && !(this.two && usage >= 35040 && usage <= 35050)) return this.fail(1280, 'bufferData: wrong target or usage'); const b = bufferAt(this, target); if (!b) return this.fail(1282, 'bufferData: no buffer'); if (data === null) return this.fail(1281, 'bufferData: no data'); if (typeof data !== 'object') { data = Math.trunc(Number(data)) || 0; if (data < 0) return this.fail(1281); if (data > 1 << 29) return this.fail(1285); b.data = new Uint8Array(data); } else if (data === null || data === undefined) return this.fail(1281); else b.data = bytes(data, from, length).slice(); b.usage = usage; b.version++; return undefined; },
    bufferSubData(target, offset, data, from = 0, length = 0) { if (!(this.two ? BUFFERS2 : BUFFERS).has(target)) return this.fail(1280, 'bufferSubData: wrong target'); if (data === null || data === undefined) return undefined; const b = bufferAt(this, target); if (!b) return this.fail(1282, 'bufferSubData: no buffer'); const src = bytes(data, from, length); if (offset < 0 || offset + src.length > b.data.length) return this.fail(1281, 'bufferSubData: out of range'); b.data.set(src, offset); b.version++; return undefined; },
    getBufferParameter(target, name) { const b = bufferAt(this, target); if (!b) return this.fail(1282); return name === 34660 ? b.data.length : name === 34661 ? b.usage : this.fail(1280); },
    copyBufferSubData(from, to, a, b, size) { const s = bufferAt(this, from), d = bufferAt(this, to); if (!s || !d) return this.fail(1282); if (a < 0 || b < 0 || a + size > s.data.length || b + size > d.data.length) return this.fail(1281); d.data.set(s.data.slice(a, a + size), b); d.version++; return undefined; },
    getBufferSubData(target, offset, view, from = 0, length = 0) { const b = bufferAt(this, target); if (!b) return this.fail(1282); const out = bytes(view, from, length); if (offset + out.length > b.data.length) return this.fail(1281); out.set(b.data.subarray(offset, offset + out.length)); return undefined; },
    bindBufferBase(target, index, o) { const b = inside(o); this.buffers.set(target, b); (target === 35982 ? this.feedback.buffers : this.indexed[35345])[index] = b ? { buffer: b, offset: 0, size: undefined } : null; if (b) b.kind = b.kind || 1; }, bindBufferRange(target, index, o, offset, size) { const b = inside(o); this.buffers.set(target, b); (target === 35982 ? this.feedback.buffers : this.indexed[35345])[index] = b ? { buffer: b, offset, size } : null; if (b) b.kind = b.kind || 1; },
    getIndexedParameter(name, index) { const l = name === 35983 || name === 35972 || name === 35973 ? this.feedback.buffers : this.indexed[35345], b = l[index]; return name === 35983 || name === 35368 ? b ? b.buffer.object : null : name === 35972 || name === 35369 ? b ? b.offset : 0 : b ? b.size || 0 : 0; },

    // Attributes
    enableVertexAttribArray(i) { i >>>= 0; if (i < ATTRIBS) this.vao.attribs[i].enabled = true; else this.fail(1281); }, disableVertexAttribArray(i) { i >>>= 0; if (i < ATTRIBS) this.vao.attribs[i].enabled = false; else this.fail(1281); },
    vertexAttribPointer(i, size, type, normalized, stride, offset) { pointer(this, i, size, type, !!normalized, stride, offset, false); }, vertexAttribIPointer(i, size, type, stride, offset) { pointer(this, i, size, type, false, stride, offset, true); }, vertexAttribDivisor(i, d) { i >>>= 0; if (i < ATTRIBS) this.vao.attribs[i].divisor = d >>> 0; else this.fail(1281); },
    getVertexAttrib(i, name) { const a = this.vao.attribs[i]; if (!a) return this.fail(1281); return { 34338: a.enabled, 34339: a.size, 34340: a.stride, 34341: a.type, 34922: a.normalized, 34975: a.buffer ? a.buffer.object : null, 34342: new Float32Array(this.values[i].v), 35070: a.divisor, 35069: a.integer }[name] ?? null; }, getVertexAttribOffset(i) { return this.vao.attribs[i] ? this.vao.attribs[i].offset : 0; },
    createVertexArray() { return make(WebGLVertexArrayObject, this, newVao()); }, bindVertexArray(o) { const v = inside(o); if (v && v.deleted) return this.fail(1282); this.vao = v || this.defaultVao; if (v) v.bound = true; return undefined; }, deleteVertexArray(o) { const v = inside(o); if (!v) return; v.deleted = true; if (this.vao === v) this.vao = this.defaultVao; }, isVertexArray(o) { return o instanceof WebGLVertexArrayObject && !inside(o).deleted && !!inside(o).bound; },
    vertexAttrib1f(i, x) { value(this, i, [x, 0, 0, 1]); }, vertexAttrib2f(i, x, y) { value(this, i, [x, y, 0, 1]); }, vertexAttrib3f(i, x, y, z) { value(this, i, [x, y, z, 1]); }, vertexAttrib4f(i, x, y, z, w) { value(this, i, [x, y, z, w]); }, vertexAttrib1fv(i, v) { value(this, i, [v[0], 0, 0, 1]); }, vertexAttrib2fv(i, v) { value(this, i, [v[0], v[1], 0, 1]); }, vertexAttrib3fv(i, v) { value(this, i, [v[0], v[1], v[2], 1]); }, vertexAttrib4fv(i, v) { value(this, i, [...v].slice(0, 4)); }, vertexAttribI4i(i, x, y, z, w) { value(this, i, [x, y, z, w]); }, vertexAttribI4ui(i, x, y, z, w) { value(this, i, [x, y, z, w]); }, vertexAttribI4iv(i, v) { value(this, i, [...v].slice(0, 4)); }, vertexAttribI4uiv(i, v) { value(this, i, [...v].slice(0, 4)); },

    // Shaders
    createShader(type) { if (type !== 35632 && type !== 35633) return this.fail(1280); return make(WebGLShader, this, { type, source: '', result: null }); }, deleteShader(o) { const s = inside(o); if (s) s.deleted = true; }, isShader(o) { return o instanceof WebGLShader && !inside(o).deleted; },
    shaderSource(o, source) { inside(o).source = String(source); }, getShaderSource(o) { return inside(o).source; }, compileShader(o) { const s = inside(o); s.result = glsl.compile(s.source, s.type === 35633 ? 'vertex' : 'fragment', this.enabled); }, getShaderParameter(o, name) { const s = inside(o); return name === 35713 ? !!(s.result && s.result.ok) : name === 35663 ? s.type : name === 35712 ? s.deleted : name === 37297 ? true : this.fail(1280); }, getShaderInfoLog(o) { const s = inside(o); return s.result ? s.result.log : ''; },
    getShaderPrecisionFormat(shader, type) { return type >= 36339 ? new WebGLShaderPrecisionFormat(31, 30, 0) : new WebGLShaderPrecisionFormat(127, 127, 23); },
    createProgram() { return make(WebGLProgram, this, { shaders: [], bound: new Map(), ok: false, log: '', linked: null, values: null, feedbackNames: [], feedbackMode: 35980, blockBindings: [], locations: new Map() }); }, deleteProgram(o) { const p = inside(o); if (p) p.deleted = true; }, isProgram(o) { return o instanceof WebGLProgram && !inside(o).deleted; },
    attachShader(o, s) { const p = inside(o); if (p.shaders.some((x) => x.type === inside(s).type)) return this.fail(1282, 'attachShader: there is one of that type'); p.shaders.push(inside(s)); inside(s).users = (inside(s).users | 0) + 1; return undefined; }, detachShader(o, s) { const p = inside(o); if (!p.shaders.includes(inside(s))) return this.fail(1282, 'detachShader: it is not attached'); p.shaders = p.shaders.filter((x) => x !== inside(s)); inside(s).users--; return undefined; }, getAttachedShaders(o) { return inside(o).shaders.map((s) => s.object); },
    bindAttribLocation(o, i, name) { if (i >= ATTRIBS) return this.fail(1281); if (/^(gl_|webgl_|_webgl_)/.test(name)) return this.fail(1282, 'bindAttribLocation: reserved name'); if (!named(this, name)) return undefined; inside(o).bound.set(String(name), i); return undefined; }, linkProgram(o) { build(inside(o), this); }, validateProgram() { }, useProgram(o) { const p = inside(o); if (p && !p.ok) return this.fail(1282, 'useProgram: the program is not linked'); this.program = p; return undefined; },
    getProgramInfoLog(o) { return inside(o).log; },
    getProgramParameter(o, name) { const p = inside(o), L = p.linked; switch (name) { case 35714: return p.ok; case 35715: return p.ok; case 35712: return p.deleted; case 35717: return p.shaders.length; case 35718: return L ? allUniforms(L).length : 0; case 35721: return L ? L.attributes.length : 0; case 35382: return L ? L.blocks.length : 0; case 35971: return p.feedbackNames.length; case 35967: return p.feedbackMode; case 37297: return true; default: return this.fail(1280); } },
    getActiveAttrib(o, i) { const a = inside(o).linked && inside(o).linked.attributes[i]; if (!a) return this.fail(1281); return new WebGLActiveInfo(a.name, TYPES[a.type.name] || TYPES[a.type.of && a.type.of.name], a.type.k === 'array' ? a.type.len : 1); },
    getActiveUniform(o, i) { const u = inside(o).linked && allUniforms(inside(o).linked)[i]; if (!u) return this.fail(1281); return new WebGLActiveInfo(u.array ? u.name + '[0]' : u.name, TYPES[u.type.name], u.size); },
    getAttribLocation(o, name) { if (!named(this, name)) return -1; const L = inside(o).linked; if (!L) return this.fail(1282), -1; const a = L.attributes.find((x) => x.name === name); return a ? a.location : -1; },
    getUniformLocation(o, name) { name = String(name); if (!named(this, name)) return null; const p = inside(o), L = p.linked; if (!L) return this.fail(1282); if (p.locations.has(name)) return p.locations.get(name); const m = /^(.*)\[(\d+)\]$/.exec(name); let u = L.uniforms.find((x) => x.name === name), index = 0; if (!u && m) { u = L.uniforms.find((x) => x.name === m[1] && x.array); index = +m[2]; } const made = u && index < u.size ? make(WebGLUniformLocation, this, { program: p, linked: L, uniform: u, slot: u.slot + index * u.type.n, left: u.size - index }) : null; p.locations.set(name, made); return made; },
    getUniform(o, l) { const { uniform: u, slot } = inside(l), U = inside(o).values, v = Array.from(U.subarray(slot, slot + u.type.n)); if (u.type.k === 'scalar' || u.type.k === 'sampler') return u.type.base === 'b' ? !!v[0] : v[0]; return u.type.base === 'f' ? new Float32Array(v) : u.type.base === 'b' ? v.map(Boolean) : u.type.base === 'u' ? new Uint32Array(v) : new Int32Array(v); },
    getFragDataLocation(o, name) { const x = inside(o).linked && inside(o).linked.outputs.find((y) => y.name === name); return x ? (x.at - LAYOUT.OUT) / 4 : -1; },
    getUniformBlockIndex(o, name) { const i = inside(o).linked ? inside(o).linked.blocks.findIndex((b) => b.name === name) : -1; return i < 0 ? 4294967295 : i; }, uniformBlockBinding(o, i, binding) { inside(o).blockBindings[i] = binding; }, getActiveUniformBlockName(o, i) { const b = inside(o).linked.blocks[i]; return b ? b.name : this.fail(1281); },
    getActiveUniformBlockParameter(o, i, name) { const p = inside(o), b = p.linked.blocks[i]; if (!b) return this.fail(1281); const all = allUniforms(p.linked); switch (name) { case 35391: return p.blockBindings[i]; case 35392: return Math.ceil(b.size / 16) * 16; case 35394: return b.infos.length; case 35395: return new Uint32Array(b.infos.map((n) => all.findIndex((u) => u.info === n))); default: return true; } },
    getUniformIndices(o, names) { const all = allUniforms(inside(o).linked); return [...names].map((n) => { const i = all.findIndex((u) => u.name === n || u.name + '[0]' === n); return i < 0 ? 4294967295 : i; }); },
    getActiveUniforms(o, indices, name) { const p = inside(o), all = allUniforms(p.linked); return [...indices].map((i) => { const u = all[i], n = u && u.info; switch (name) { case 35383: return TYPES[u.type.name]; case 35384: return u.size; case 35386: return n ? u.block : -1; case 35387: return n ? n.offset : -1; case 35388: return n ? n.arrayStride : -1; case 35389: return n ? n.matrixStride : -1; default: return n ? n.rowMajor : false; } }); },

    // Textures
    createTexture() { return make(WebGLTexture, this, { target: 0, levels: [], faces: null, params: texParams(this.two), immutable: 0, resolved: null }); }, deleteTexture(o) { const t = inside(o); if (!t || t.deleted) return; t.deleted = true; for (const u of this.units) for (const k of [3553, 34067, 32879, 35866]) if (u[k] === t) u[k] = null; for (const f of [this.draw, this.read]) if (f) { f.colors = f.colors.map((a) => a && a.texture === t ? null : a); if (f.depth && f.depth.texture === t) f.depth = null; if (f.stencil && f.stencil.texture === t) f.stencil = null; } }, isTexture(o) { return o instanceof WebGLTexture && !inside(o).deleted && inside(o).target !== 0; },
    activeTexture(u) { if (u < 33984 || u >= 33984 + UNITS) this.fail(1280); else this.unit = u - 33984; },
    bindTexture(target, o) { if (![3553, 34067].includes(target) && !(this.two && [32879, 35866].includes(target))) return this.fail(1280, 'bindTexture: wrong target'); const t = inside(o); if (t) { if (t.deleted) return this.fail(1282); if (t.target && t.target !== target) return this.fail(1282, 'bindTexture: the texture is of another kind'); if (!t.target) { t.target = target; if (target === 34067) t.faces = [[], [], [], [], [], []]; } } this.units[this.unit][target] = t; return undefined; },
    texParameteri(target, name, v) { texParameter(this, target, name, v); }, texParameterf(target, name, v) { texParameter(this, target, name, v); },
    getTexParameter(target, name) { const t = this.units[this.unit][target]; if (!t) return this.fail(1282); const p = t.params; return { 10240: p.mag, 10241: p.min, 10242: p.wrapS, 10243: p.wrapT, 32882: p.wrapR, 33082: p.minLod, 33083: p.maxLod, 33084: p.base, 33085: p.max, 34892: p.compareMode, 34893: p.compareFunc, 34046: p.aniso, 37167: !!t.immutable, 33503: t.immutable }[name] ?? this.fail(1280); },
    texImage2D(target, l, internal, ...rest) {
      const face = faceOf(target), t = this.units[this.unit][face >= 0 ? 34067 : target]; if (!t) return this.fail(1282, 'texImage2D: no texture'); if (t.immutable) return this.fail(1282, 'texImage2D: the texture cannot change');
      let w, h, format_, type, source, from = 0; if (rest.length === 3) { [format_, type, source] = rest; const s = pixels(this, source); if (!s) return undefined; w = s.width; h = s.height; source = s; } else { [w, h, , format_, type, source, from = 0] = rest; if (source && typeof source === 'object' && !ArrayBuffer.isView(source)) { source = pixels(this, source, w, h); if (!source) return undefined; } }
      const info = infoFor(this, internal, format_, type); if (!info) return this.fail(1282, 'texImage2D: wrong format'); if (w < 0 || h < 0 || w > MAX_SIZE || h > MAX_SIZE || l < 0) return this.fail(1281, 'texImage2D: wrong size');
      const image = makeImage(info, w, h); if (!image) return this.fail(1285, 'texImage2D: too large'); image.format = internal; (face >= 0 ? t.faces[face] : t.levels)[l] = image; t.version++; return fillImage(this, image, 0, 0, 0, w, h, 1, format_, type, source, from, 'texImage2D');
    },
    texSubImage2D(target, l, x, y, ...rest) {
      const face = faceOf(target), t = this.units[this.unit][face >= 0 ? 34067 : target], image = t && (face >= 0 ? t.faces[face] : t.levels)[l]; if (!image) return this.fail(1282, 'texSubImage2D: no texture');
      let w, h, format_, type, source, from = 0; if (rest.length === 3) { [format_, type, source] = rest; const s = pixels(this, source); if (!s) return undefined; w = s.width; h = s.height; source = s; } else { [w, h, format_, type, source, from = 0] = rest; if (source && typeof source === 'object' && !ArrayBuffer.isView(source)) { source = pixels(this, source, w, h); if (!source) return undefined; } }
      if (x < 0 || y < 0 || x + w > image.w || y + h > image.h) return this.fail(1281, 'texSubImage2D: out of range'); t.version++; return fillImage(this, image, x, y, 0, w, h, 1, format_, type, source, from, 'texSubImage2D');
    },
    texImage3D(target, l, internal, w, h, d, border, format_, type, source, from = 0) { const t = this.units[this.unit][target]; if (!t || t.immutable) return this.fail(1282); const info = infoFor(this, internal, format_, type); if (!info) return this.fail(1282, 'texImage3D: wrong format'); if (w < 0 || h < 0 || d < 0 || w > MAX_SIZE || h > MAX_SIZE || d > 2048) return this.fail(1281); if (source && typeof source === 'object' && !ArrayBuffer.isView(source)) { source = pixels(this, source); if (!source) return undefined; } const image = makeImage(info, w, h, d); if (!image) return this.fail(1285); image.format = internal; t.levels[l] = image; t.version++; return fillImage(this, image, 0, 0, 0, w, h, d, format_, type, source, from, 'texImage3D'); },
    texSubImage3D(target, l, x, y, z, w, h, d, format_, type, source, from = 0) { const t = this.units[this.unit][target], image = t && t.levels[l]; if (!image) return this.fail(1282); if (x < 0 || y < 0 || z < 0 || x + w > image.w || y + h > image.h || z + d > image.d) return this.fail(1281); if (source && typeof source === 'object' && !ArrayBuffer.isView(source)) { source = pixels(this, source); if (!source) return undefined; } t.version++; return fillImage(this, image, x, y, z, w, h, d, format_, type, source, from, 'texSubImage3D'); },
    texStorage2D(target, count, internal, w, h) { const t = this.units[this.unit][target], info = F.get(internal); if (!t || t.immutable) return this.fail(1282); if (!info || count < 1 || w < 1 || h < 1 || w > MAX_SIZE || h > MAX_SIZE) return this.fail(1281); for (let l = 0; l < count; l++) for (const set of t.faces || [t.levels]) { set[l] = makeImage(info, Math.max(1, w >> l), Math.max(1, h >> l)); if (!set[l]) return this.fail(1285); set[l].format = internal; } t.immutable = count; t.version++; return undefined; },
    texStorage3D(target, count, internal, w, h, d) { const t = this.units[this.unit][target], info = F.get(internal); if (!t || t.immutable) return this.fail(1282); if (!info || count < 1) return this.fail(1281); for (let l = 0; l < count; l++) { t.levels[l] = makeImage(info, Math.max(1, w >> l), Math.max(1, h >> l), target === 32879 ? Math.max(1, d >> l) : d); if (!t.levels[l]) return this.fail(1285); t.levels[l].format = internal; } t.immutable = count; t.version++; return undefined; },
    copyTexImage2D(target, l, internal, x, y, w, h) { const face = faceOf(target), t = this.units[this.unit][face >= 0 ? 34067 : target], info = F.get(internal); if (!t || !info) return this.fail(1282); const image = makeImage(info, w, h); if (!image) return this.fail(1285); (face >= 0 ? t.faces[face] : t.levels)[l] = image; t.version++; copyInto(this, image, 0, 0, 0, x, y, w, h); return undefined; },
    copyTexSubImage2D(target, l, dx, dy, x, y, w, h) { const face = faceOf(target), t = this.units[this.unit][face >= 0 ? 34067 : target], image = t && (face >= 0 ? t.faces[face] : t.levels)[l]; if (!image) return this.fail(1282); t.version++; copyInto(this, image, dx, dy, 0, x, y, w, h); return undefined; },
    copyTexSubImage3D(target, l, dx, dy, dz, x, y, w, h) { const t = this.units[this.unit][target], image = t && t.levels[l]; if (!image) return this.fail(1282); t.version++; copyInto(this, image, dx, dy, dz, x, y, w, h); return undefined; },
    generateMipmap(target) { const t = this.units[this.unit][target]; if (!t) return this.fail(1282, 'generateMipmap: no texture'); for (const set of t.faces || [t.levels]) { let image = set[t.params.base]; if (!image) return this.fail(1282, 'generateMipmap: no picture'); if (image.info.kind === 'd' || image.info.kind === 'i' || image.info.kind === 'u') return this.fail(1282); for (let l = t.params.base + 1; image.w > 1 || image.h > 1 || target === 32879 && image.d > 1; l++) { if (t.immutable && l >= t.immutable) break; const next = halved(image, target === 32879); set[l] = next; image = next; } } t.version++; return undefined; },
    compressedTexImage2D() { this.fail(1280, 'compressed textures are not supported'); }, compressedTexSubImage2D() { this.fail(1280); }, compressedTexImage3D() { this.fail(1280); }, compressedTexSubImage3D() { this.fail(1280); },
    createSampler() { return make(WebGLSampler, this, { params: texParams(true) }); }, deleteSampler(o) { const s = inside(o); if (s) { s.deleted = true; for (const u of this.units) if (u.sampler === s) u.sampler = null; } }, isSampler(o) { return o instanceof WebGLSampler && !inside(o).deleted; }, bindSampler(unit, o) { if (unit < UNITS) this.units[unit].sampler = inside(o); }, samplerParameteri(o, name, v) { setParam(this, inside(o), name, v); }, samplerParameterf(o, name, v) { setParam(this, inside(o), name, v); }, getSamplerParameter(o, name) { const p = inside(o).params; return { 10240: p.mag, 10241: p.min, 10242: p.wrapS, 10243: p.wrapT, 32882: p.wrapR, 33082: p.minLod, 33083: p.maxLod, 34892: p.compareMode, 34893: p.compareFunc }[name] ?? null; },

    // Framebuffers
    createFramebuffer() { return make(WebGLFramebuffer, this, { colors: [], depth: null, stencil: null, drawBuffers: [36064], readBuffer: 36064 }); }, deleteFramebuffer(o) { const f = inside(o); if (!f) return; f.deleted = true; if (this.draw === f) this.draw = null; if (this.read === f) this.read = null; }, isFramebuffer(o) { return o instanceof WebGLFramebuffer && !inside(o).deleted && !!inside(o).bound; },
    bindFramebuffer(target, o) { if (target !== 36160 && !(this.two && (target === 36008 || target === 36009))) return this.fail(1280, 'bindFramebuffer: wrong target'); const f = inside(o); if (f && f.deleted) return this.fail(1282); if (f) f.bound = true; if (target === 36160 || target === 36009) this.draw = f; if (target === 36160 || target === 36008) this.read = f; return undefined; }, checkFramebufferStatus(target) { if (target !== 36160 && !(this.two && (target === 36008 || target === 36009))) { this.fail(1280); return 0; } return this.status(target === 36008 ? this.read : this.draw); },
    framebufferTexture2D(target, point, tt, o, l) { const t = inside(o); if (tt !== 3553 && faceOf(tt) < 0) { this.fail(1280); return; } if (t && t.target !== (faceOf(tt) >= 0 ? 34067 : 3553)) { this.fail(1282, 'framebufferTexture2D: the texture is of another kind'); return; } if (t && l && !this.two) { this.fail(1281); return; } attach(this, target, point, t ? { texture: t, face: Math.max(0, faceOf(tt)), level: l, layer: 0 } : null); }, framebufferTextureLayer(target, point, o, l, layer) { const t = inside(o); attach(this, target, point, t ? { texture: t, face: 0, level: l, layer } : null); }, framebufferRenderbuffer(target, point, rt, o) { const r = inside(o); if (rt !== 36161) { this.fail(1280); return; } if (r && !r.bound) { this.fail(1282, 'framebufferRenderbuffer: it was never bound'); return; } attach(this, target, point, r ? { renderbuffer: r } : null); },
    getFramebufferAttachmentParameter(target, point, name) { if (target !== 36160 && !(this.two && (target === 36008 || target === 36009))) return this.fail(1280); const f = target === 36008 ? this.read : this.draw; if (!f && !this.two) return this.fail(1282, 'getFramebufferAttachmentParameter: no framebuffer'); if (!f) return name === 36048 ? 33304 : name === 33296 ? 9729 : name === 33297 ? 35863 : name === 33302 ? 24 : 8; const a = point === 36096 ? f.depth : point === 36128 ? f.stencil : point === 33306 ? f.depth : f.colors[point - 36064]; if (!a) return name === 36048 ? 0 : this.fail(1280); if (a.renderbuffer && name >= 36050 && name <= 36052) return this.fail(1280); switch (name) { case 36048: return a.renderbuffer ? 36161 : 5890; case 36049: return (a.renderbuffer || a.texture).object; case 36050: return a.level || 0; case 36051: return a.texture && a.texture.faces ? 34069 + a.face : 0; case 36052: return a.layer || 0; case 33296: return 9729; case 33297: return 35863; case 33298: case 33299: case 33300: case 33301: case 33302: case 33303: return 8; default: return this.fail(1280); } },
    createRenderbuffer() { return make(WebGLRenderbuffer, this, { image: null, format: 32854, samples: 0 }); }, deleteRenderbuffer(o) { const r = inside(o); if (!r) return; r.deleted = true; if (this.renderbuffer === r) this.renderbuffer = null; }, isRenderbuffer(o) { return o instanceof WebGLRenderbuffer && !inside(o).deleted && !!inside(o).bound; }, bindRenderbuffer(target, o) { if (target !== 36161) { this.fail(1280); return; } const next = inside(o); if (next && next.deleted) { this.fail(1282); return; } this.renderbuffer = next; if (this.renderbuffer) this.renderbuffer.bound = true; }, renderbufferStorage(target, f, w, h) { storage(this, 0, f, w, h); }, renderbufferStorageMultisample(target, samples, f, w, h) { storage(this, samples, f, w, h); },
    getRenderbufferParameter(target, name) { const r = this.renderbuffer; if (!r) return this.fail(1282); const i = r.image; return { 36162: i ? i.w : 0, 36163: i ? i.h : 0, 36164: r.format, 36011: r.samples, 36176: 8, 36177: 8, 36178: 8, 36179: 8, 36180: 24, 36181: i && i.stencil ? 8 : 0 }[name] ?? this.fail(1280); }, getInternalformatParameter(target, f, name) { return name === 32937 ? new Int32Array(F.has(f) ? [4] : []) : null; },
    drawBuffers(l) { if (this.draw) this.draw.drawBuffers = [...l]; else this.drawBuffers = [...l]; }, readBuffer(b) { if (this.read) this.read.readBuffer = b; else this.readBuffer = b; }, invalidateFramebuffer() { }, invalidateSubFramebuffer() { },
    clearBufferfv(buffer, i, v, from = 0) { clearBuffer(this, buffer, i, part(v, from)); }, clearBufferiv(buffer, i, v, from = 0) { clearBuffer(this, buffer, i, part(v, from)); }, clearBufferuiv(buffer, i, v, from = 0) { clearBuffer(this, buffer, i, part(v, from)); }, clearBufferfi(buffer, i, depth, stencil) { const t = this.target(); if (!t) return; if (t.depth) this.fillDepth(t, clamp01(depth)); if (t.stencil) this.fillStencil(t, stencil); },
    blitFramebuffer(...a) { blit(this, ...a); },
    readPixels(x, y, w, h, format_, type, view, offset = 0) { if (w < 0 || h < 0) return this.fail(1281, 'readPixels: negative size'); if (!channelsOf(format_) || format_ === 6402 || format_ === 34041 || format_ === 6409 || format_ === 6410 || !VIEWS[type] || type === 36269 || type === 34042) return this.fail(1280, 'readPixels: wrong format'); if (view && typeof view === 'object' && !(view instanceof VIEWS[type]) && !(type === 5121 && view instanceof Uint8ClampedArray)) return this.fail(1282, 'readPixels: the array is of another type'); if (type === 5121 && format_ !== 6408 && !this.two) return this.fail(1282); if (typeof view === 'number') { const b = this.buffers.get(35051); if (!b) return this.fail(1282); const Type = VIEWS[type]; return this.readPixels(x, y, w, h, format_, type, new Type(b.data.buffer, view, Math.floor((b.data.length - view) / Type.BYTES_PER_ELEMENT)), 0); } if (!view) return this.fail(1281); return this.readPixels(x, y, w, h, format_, type, view instanceof Uint8ClampedArray ? new Uint8Array(view.buffer, view.byteOffset, view.length) : view, offset); },

    // Drawing
    drawArrays(m, f, c) { return this.drawArrays(m, int(f), int(c), 1, 'drawArrays'); }, drawElements(m, c, t, o) { return this.drawElements(m, int(c), t, num(o), 1, 'drawElements'); }, drawArraysInstanced(m, f, c, n) { return this.drawArrays(m, int(f), int(c), int(n), 'drawArraysInstanced'); }, drawElementsInstanced(m, c, t, o, n) { return this.drawElements(m, int(c), t, num(o), int(n), 'drawElementsInstanced'); }, drawRangeElements(m, a, b, c, t, o) { return this.drawElements(m, int(c), t, num(o), 1, 'drawRangeElements'); },
    createQuery() { return make(WebGLQuery, this, { result: 0, target: 0, done: false }); }, deleteQuery(o) { const q = inside(o); if (q) q.deleted = true; }, isQuery(o) { return o instanceof WebGLQuery && !inside(o).deleted; }, beginQuery(target, o) { const q = inside(o); q.target = target; q.done = false; this.queries.set(target, q); this.passed = false; this.feedback.written = 0; }, endQuery(target) { const q = this.queries.get(target); if (!q) return this.fail(1282); q.result = target === 35976 ? this.feedback.written | 0 : +!!this.passed; q.done = true; this.queries.delete(target); return undefined; }, getQuery(target) { const q = this.queries.get(target); return q ? q.object : null; }, getQueryParameter(o, name) { const q = inside(o); return name === 34919 ? q.done : q.result; },
    fenceSync() { return make(WebGLSync, this, {}); }, isSync(o) { return o instanceof WebGLSync && !inside(o).deleted; }, deleteSync(o) { const s = inside(o); if (s) s.deleted = true; }, clientWaitSync() { return 37146; }, waitSync() { }, getSyncParameter(o, name) { return { 37138: 37142, 37139: 37143, 37140: 37145, 37141: 0 }[name]; },
    createTransformFeedback() { return make(WebGLTransformFeedback, this, { active: false, paused: false, buffers: [], at: 0, written: 0 }); }, deleteTransformFeedback(o) { const t = inside(o); if (t) t.deleted = true; }, isTransformFeedback(o) { return o instanceof WebGLTransformFeedback && !inside(o).deleted; }, bindTransformFeedback(target, o) { this.feedback = inside(o) || this.defaultFeedback; }, beginTransformFeedback() { Object.assign(this.feedback, { active: true, paused: false, at: 0, written: 0 }); }, endTransformFeedback() { this.feedback.active = false; }, pauseTransformFeedback() { this.feedback.paused = true; }, resumeTransformFeedback() { this.feedback.paused = false; }, transformFeedbackVaryings(o, names, mode) { const p = inside(o); p.feedbackNames = [...names].map(String); p.feedbackMode = mode; }, getTransformFeedbackVarying(o, i) { const x = inside(o).linked.feedback[i]; return x ? new WebGLActiveInfo(x.name, TYPES[x.type.name], 1) : null; },
    getParameter(name) { return parameter(this, name); },
    makeXRCompatible() { return Promise.resolve(); },
  };
  const named = (core, name) => { if (String(name).length > (core.two ? 1024 : 256)) { core.fail(1281, 'the name is too long'); return false; } if (/["$'@\\`\u0080-\uffff\u0000-\u0008]/.test(name)) { core.fail(1281, 'the name has a character shaders cannot have'); return false; } return true; };
  const FINE = new Set(['isContextLost', 'getError', 'getContextAttributes', 'getExtension', 'getSupportedExtensions']), native_restore = (core) => { core.dirty = true; };
  const gl_side = (core, face, set) => { if (face === 1028 || face === 1032) set(core.stencilSide[0]); if (face === 1029 || face === 1032) set(core.stencilSide[1]); };
  const bufferAt = (core, target) => target === 34963 ? core.vao.elements : core.buffers.get(target) || null;
  const bytes = (v, from = 0, length = 0) => { if (v instanceof ArrayBuffer || typeof SharedArrayBuffer !== 'undefined' && v instanceof SharedArrayBuffer) return new Uint8Array(v); const size = v.BYTES_PER_ELEMENT || 1, all = v.length ?? v.byteLength, n = Math.min(length || all - from, Math.max(all - from, 0)); return new Uint8Array(v.buffer, v.byteOffset + from * size, n * size); };
  const pointer = (core, i, size, type, normalized, stride, offset, integer) => { i >>>= 0; if (i >= ATTRIBS || size < 1 || size > 4 || stride < 0 || stride > 255 || offset < 0) return core.fail(1281, 'vertexAttribPointer: wrong value'); if (!(integer ? [5120, 5121, 5122, 5123, 5124, 5125] : core.two ? [5120, 5121, 5122, 5123, 5124, 5125, 5126, 5131, 33640, 36255] : [5120, 5121, 5122, 5123, 5126]).includes(type)) return core.fail(1280, 'vertexAttribPointer: wrong type'); if ((type === 33640 || type === 36255) && size !== 4) return core.fail(1282); if (stride % VIEWS[type].BYTES_PER_ELEMENT || offset % VIEWS[type].BYTES_PER_ELEMENT) return core.fail(1282, 'vertexAttribPointer: misaligned'); const buffer = core.buffers.get(34962) || null; if (!buffer && offset) return core.fail(1282); Object.assign(core.vao.attribs[i], { buffer, size, type, normalized, stride, offset, integer }); return undefined; };
  const value = (core, i, v) => { i >>>= 0; if (i < ATTRIBS) core.values[i] = { v: v.map(Number) }; else core.fail(1281); };
  const allUniforms = (L) => L.everything || (L.everything = [...L.uniforms, ...L.blocks.flatMap((b) => b.infos.map((info) => ({ name: info.name, type: info.type, size: info.size, array: info.array, info, block: b.index })))]);
  const setParam = (core, holder, name, v) => { const p = holder.params; switch (name) { case 10240: p.mag = v; break; case 10241: p.min = v; break; case 10242: p.wrapS = v; break; case 10243: p.wrapT = v; break; case 32882: p.wrapR = v; break; case 33082: p.minLod = v; break; case 33083: p.maxLod = v; break; case 33084: p.base = v; break; case 33085: p.max = v; break; case 34892: p.compareMode = v; break; case 34893: p.compareFunc = v; break; case 34046: p.aniso = v; break; default: core.fail(1280); return; } holder.version++; };
  const texParameter = (core, target, name, v) => { const t = core.units[core.unit][target]; if (!t) core.fail(1282, 'texParameter: no texture'); else setParam(core, t, name, v); };
  const HALF = { 6408: K.RGBA16F, 6407: K.RGB16F, 6409: 'l', 6410: 'la', 6406: 'a' }, FULL = { 6408: K.RGBA32F, 6407: K.RGB32F, 6409: 'l', 6410: 'la', 6406: 'a' }, floatInfo = new Map();
  const infoFor = (core, internal, format_, type) => {
    if (!channelsOf(format_) || !VIEWS[type]) return null;
    if (type === 5126 || type === 36193 || type === 5131) { const table = type === 5126 ? FULL : HALF; if (internal === format_ && table[format_]) { const f = table[format_]; if (typeof f === 'number') return F.get(f); const key = f + type; if (!floatInfo.has(key)) floatInfo.set(key, { name: 'float', kind: 'f', channels: f, filter: type !== 5126, draw: false }); return floatInfo.get(key); } }
    if (internal === 35906) return F.get(K.SRGB8_ALPHA8); if (internal === 6402 && !core.two && !core.extensions.has('WEBGL_depth_texture')) return null; return F.get(internal) || null;
  };
  // The pixels of something in the page.
  const pixels = (core, source, w, h) => { const s = platform.pixelsOf(source); if (!s) { return null; } if (!s.clean) throw new platform.DOMException('The image comes from another site.', 'SecurityError'); if (w !== undefined && (w !== s.width || h !== s.height)) { const data = new Uint8Array(w * h * 4); for (let y = 0; y < Math.min(h, s.height); y++) data.set(s.data.subarray(y * s.width * 4, (y * s.width + Math.min(w, s.width)) * 4), y * w * 4); return { width: w, height: h, data, page: true }; } return { ...s, page: true }; };
  const fillImage = (core, image, x, y, z, w, h, d, format_, type, source, from, name) => {
    if (typeof source === 'number' && core.buffers.get(35052)) { const b = core.buffers.get(35052), Type = VIEWS[type]; source = new Type(b.data.buffer, source, Math.floor((b.data.length - source) / Type.BYTES_PER_ELEMENT)); }
    if (!source) return undefined; const u = core.unpack;
    if (source.page) { const px = [0, 0, 0, 0], s = source.data; for (let j = 0; j < h; j++) for (let i = 0; i < w; i++) { const p = ((u.flip ? h - 1 - j : j) * w + i) * 4; let r = s[p] / 255, g = s[p + 1] / 255, b = s[p + 2] / 255; const a = s[p + 3] / 255; if (u.premultiply) { r *= a; g *= a; b *= a; } px[0] = r; px[1] = g; px[2] = b; px[3] = a; if (format_ === 6410) px[1] = a; else if (format_ === 6406) px[0] = a; put(image, ((z) * image.h + y + j) * image.w + x + i, px, format_); } return undefined; }
    const Type = VIEWS[type], view = source instanceof Type ? source : source instanceof Uint8ClampedArray && Type === Uint8Array ? new Uint8Array(source.buffer, source.byteOffset, source.length) : null; if (!view) return core.fail(1282, `${name}: the data is of another type`);
    if (!core.upload(image, x, y, z, w, h, d, format_, type, view, from, u.flip, u.premultiply)) return core.fail(1282, `${name}: too little data`); return undefined;
  };
  const copyInto = (core, image, dx, dy, dz, x, y, w, h) => { const target = core.target(core.read); if (!target) return core.fail(1286); const i = core.read ? core.read.readBuffer - 36064 : 0, from = target.colors[i]; if (!from) return core.fail(1282); const data = core.resolved(from, target.layers ? target.layers[i] : 0), px = [0, 0, 0, 0]; for (let j = 0; j < h; j++) for (let k = 0; k < w; k++) { const X = x + k, Y = y + j; if (X < 0 || Y < 0 || X >= from.w || Y >= from.h || dx + k >= image.w || dy + j >= image.h) continue; const p = (Y * from.w + X) * 4; for (let c = 0; c < 4; c++) px[c] = data[p + c] * from.scale; if (image.info.channels === 'a') px[0] = px[3]; if (image.info.channels === 'la') px[1] = px[3]; put(image, (dz * image.h + dy + j) * image.w + dx + k, px, 0); } return undefined; };
  const halved = (image, deep) => { const w = Math.max(1, image.w >> 1), h = Math.max(1, image.h >> 1), d = deep ? Math.max(1, image.d >> 1) : image.d, out = makeImage(image.info, w, h, d), a = image.data, b = out.data, round = image.info.kind === 'u8' ? 0.5 : 0; out.format = image.format; for (let z = 0; z < d; z++) for (let y = 0; y < h; y++) for (let x = 0; x < w; x++) { const z0 = deep ? Math.min(z * 2, image.d - 1) : z, z1 = deep ? Math.min(z * 2 + 1, image.d - 1) : z, y0 = Math.min(y * 2, image.h - 1), y1 = Math.min(y * 2 + 1, image.h - 1), x0 = Math.min(x * 2, image.w - 1), x1 = Math.min(x * 2 + 1, image.w - 1), at = ((z * h + y) * w + x) * 4; for (let c = 0; c < 4; c++) { let sum = 0; for (const Z of [z0, z1]) for (const Y of [y0, y1]) for (const X of [x0, x1]) sum += a[((Z * image.h + Y) * image.w + X) * 4 + c]; b[at + c] = sum / 8 + round; } } return out; };
  const attach = (core, target, point, a) => { if (target !== 36160 && !(core.two && (target === 36008 || target === 36009))) { core.fail(1280, 'framebuffer: wrong target'); return; } const f = target === 36008 ? core.read : core.draw; if (!f) { core.fail(1282, 'nothing can be attached to the screen'); return; } if (point === 36096) f.depth = a; else if (point === 36128) f.stencil = a; else if (point === 33306) f.depth = f.stencil = a; else if (point >= 36064 && point < 36072) f.colors[point - 36064] = a; else core.fail(1280); };
  const storage = (core, samples, f, w, h) => { if (!core.two && ![32854, 32855, 36194, 33189, 36168, 34041, 35907, 34842, 34836].includes(f)) { core.fail(1280, 'renderbufferStorage: wrong format'); return; } const r = core.renderbuffer, info = F.get(f); if (!r) { core.fail(1282); return; } if (!info) { core.fail(1280, 'renderbufferStorage: wrong format'); return; } if (w < 0 || h < 0 || w > MAX_SIZE || h > MAX_SIZE) { core.fail(1281); return; } const real = info.kind === 's' ? { ...DEPTH_INFO } : info, image = makeImage(real, w, h, 1, samples > 1 ? 4 : 1, true); if (!image) { core.fail(1285); return; } r.image = image; r.format = f; r.samples = samples > 1 ? 4 : 0; };
  const clearBuffer = (core, buffer, i, v) => { const t = core.target(); if (!t) { core.fail(1286); return; } if (!core.draw) core.dirty = true; if (buffer === 6144) { if (t.colors[i] && core.drawsTo(i)) core.fillColor(t, i, Array.from(v).slice(0, 4)); } else if (buffer === 6145) { if (t.depth) core.fillDepth(t, clamp01(v[0])); } else if (buffer === 6146 && t.stencil) core.fillStencil(t, v[0]); };
  const blit = (core, sx0, sy0, sx1, sy1, dx0, dy0, dx1, dy1, mask, filter) => {
    const s = core.target(core.read), d = core.target(); if (!s || !d) { core.fail(1286); return; } if (!core.draw) core.dirty = true; const [bx0, by0, bx1, by1] = core.bounds(d), kx = (sx1 - sx0) / (dx1 - dx0), ky = (sy1 - sy0) / (dy1 - dy0), X0 = Math.max(bx0, Math.min(dx0, dx1)), X1 = Math.min(bx1, Math.max(dx0, dx1)), Y0 = Math.max(by0, Math.min(dy0, dy1)), Y1 = Math.min(by1, Math.max(dy0, dy1));
    const each_ = (f) => { for (let y = Y0; y < Y1; y++) for (let x = X0; x < X1; x++) f(x, y, sx0 + (x + 0.5 - dx0) * kx, sy0 + (y + 0.5 - dy0) * ky); };
    if (mask & 16384) { const index = core.read ? core.read.readBuffer - 36064 : 0, from = s.colors[index]; if (from) { const data = core.resolved(from, s.layers ? s.layers[index] : 0); d.colors.forEach((to, i) => { if (!to || !core.drawsTo(i)) return; const k = from.scale / to.scale, round = to.info.kind === 'u8' ? 0.5 : 0, sheet = (d.layers ? d.layers[i] : 0) * to.w * to.h, linear = filter === 9729; each_((x, y, u, v) => { if (u < Math.min(sx0, sx1) || u >= Math.max(sx0, sx1) || v < Math.min(sy0, sy1) || v >= Math.max(sy0, sy1)) return; for (let c = 0; c < 4; c++) { let value_; if (linear) { const fx = Math.floor(u - 0.5), fy = Math.floor(v - 0.5), a = u - 0.5 - fx, b = v - 0.5 - fy, at = (X, Y) => data[(Math.max(0, Math.min(from.h - 1, Y)) * from.w + Math.max(0, Math.min(from.w - 1, X))) * 4 + c]; value_ = (at(fx, fy) * (1 - a) + at(fx + 1, fy) * a) * (1 - b) + (at(fx, fy + 1) * (1 - a) + at(fx + 1, fy + 1) * a) * b; } else { const X = Math.floor(u), Y = Math.floor(v); if (X < 0 || Y < 0 || X >= from.w || Y >= from.h) return; value_ = data[(Y * from.w + X) * 4 + c]; } if (c === 3 && !to.info.channels.includes('a')) continue; const p = (sheet + y * to.w + x) * to.samples * 4 + c; for (let m = 0; m < to.samples; m++) to.data[p + m * 4] = value_ * k + round; } }); }); } }
    if (mask & 256 && s.depth && d.depth) each_((x, y, u, v) => { const X = Math.floor(u), Y = Math.floor(v); if (X >= 0 && Y >= 0 && X < s.depth.w && Y < s.depth.h) for (let m = 0; m < d.depth.samples; m++) d.depth.data[(y * d.depth.w + x) * d.depth.samples + m] = s.depth.data[(Y * s.depth.w + X) * s.depth.samples]; });
    if (mask & 1024 && s.stencil && d.stencil) each_((x, y, u, v) => { const X = Math.floor(u), Y = Math.floor(v); if (X >= 0 && Y >= 0 && X < s.stencil.w && Y < s.stencil.h) for (let m = 0; m < d.stencil.samples; m++) d.stencil.stencil[(y * d.stencil.w + x) * d.stencil.samples + m] = s.stencil.stencil[(Y * s.stencil.w + X) * s.stencil.samples]; });
  };
  const parameter = (core, name) => {
    const s0 = core.stencilSide[0], s1 = core.stencilSide[1], u = core.units[core.unit], obj = (o) => o ? o.object || null : null, screen = !core.draw;
    switch (name) {
      case 7936: return 'WebKit'; case 7937: return 'WebKit WebGL'; case 7938: return core.two ? 'WebGL 2.0' : 'WebGL 1.0'; case 35724: return core.two ? 'WebGL GLSL ES 3.00' : 'WebGL GLSL ES 1.0'; case 37445: return 'Wavelength'; case 37446: return 'Wavelength software renderer';
      case 3379: case 34076: case 34024: return MAX_SIZE; case 32883: case 35071: return 2048; case 3386: return new Int32Array([MAX_SIZE, MAX_SIZE]); case 34921: return ATTRIBS; case 36347: case 36349: return 1024; case 36348: return 16; case 35661: return UNITS; case 35660: case 34930: return 16; case 35657: case 35658: return 4096; case 35659: case 37154: case 37157: return 64; case 33901: return new Float32Array([1, 1024]); case 33902: return new Float32Array([1, 1]); case 34852: case 36063: return 8; case 36183: return 4; case 35371: case 35373: return 12; case 35374: case 35375: return 24; case 35376: return 65536; case 35377: case 35379: return 200000; case 35380: return 256; case 35076: return -8; case 35077: return 7; case 33000: case 33001: return 1 << 20; case 36203: return 4294967295; case 34045: return 15; case 35968: case 35979: return 4; case 35978: return 64; case 37137: return 0; case 37447: return 0; case 34047: return 1;
      case 3410: case 3411: case 3412: return 8; case 3413: return screen ? core.attributes.alpha ? 8 : 0 : 8; case 3414: return screen ? core.attributes.depth ? 24 : 0 : 24; case 3415: return screen ? core.attributes.stencil ? 8 : 0 : 8; case 3408: return 8; case 32936: return (core.target() || core.screen).samples > 1 ? 1 : 0; case 32937: return (core.target() || core.screen).samples > 1 ? 4 : 0;
      case 2849: return core.lineWidth; case 2885: return core.cullMode; case 2886: return core.frontFace; case 2928: return new Float32Array(core.depthRange); case 2930: return core.depthMask; case 2931: return core.clearDepth; case 2932: return core.depthFunc; case 2961: return core.clearStencil; case 2962: return s0.func; case 2964: return s0.fail; case 2965: return s0.zfail; case 2966: return s0.zpass; case 2967: return s0.ref; case 2963: return s0.mask; case 2968: return s0.write; case 34816: return s1.func; case 34817: return s1.fail; case 34818: return s1.zfail; case 34819: return s1.zpass; case 36003: return s1.ref; case 36004: return s1.mask; case 36005: return s1.write;
      case 2978: return new Int32Array(core.viewport); case 3088: return new Int32Array(core.scissor); case 3106: return new Float32Array(core.clearColor); case 3107: return core.colorMask.slice(); case 10752: return core.offset[1]; case 32824: return core.offset[0]; case 32773: return new Float32Array(core.blendColor); case 32777: return core.blendEq[0]; case 34877: return core.blendEq[1]; case 32969: return core.blendFunc[0]; case 32968: return core.blendFunc[1]; case 32971: return core.blendFunc[2]; case 32970: return core.blendFunc[3];
      case 3317: return core.unpack.alignment; case 3333: return core.pack.alignment; case 37440: return core.unpack.flip; case 37441: return core.unpack.premultiply; case 37443: return core.unpack.convert; case 3314: return core.unpack.rowLength; case 3315: return core.unpack.skipRows; case 3316: return core.unpack.skipPixels; case 32877: return core.unpack.skipImages; case 32878: return core.unpack.imageHeight; case 3330: return core.pack.rowLength; case 3331: return core.pack.skipRows; case 3332: return core.pack.skipPixels;
      case 34016: return 33984 + core.unit; case 32873: return obj(u[3553]); case 34068: return obj(u[34067]); case 32874: return obj(u[32879]); case 35869: return obj(u[35866]); case 35097: return obj(u.sampler); case 34964: return obj(core.buffers.get(34962)); case 34965: return obj(core.vao.elements); case 36662: case 36663: case 35053: case 35055: case 35368: case 35983: return obj(core.buffers.get({ 36662: 36662, 36663: 36663, 35053: 35051, 35055: 35052, 35368: 35345, 35983: 35982 }[name])); case 35725: return obj(core.program); case 36006: return obj(core.draw); case 36010: return obj(core.read); case 36007: return obj(core.renderbuffer); case 34229: return core.vao === core.defaultVao ? null : obj(core.vao); case 36389: return core.feedback === core.defaultFeedback ? null : obj(core.feedback); case 36387: return core.feedback.paused; case 36388: return core.feedback.active;
      case 34467: return new Uint32Array(0); case 35738: return 5121; case 35739: return 6408; case 33170: return core.hint.get(33170) || 4352; case 35723: return core.hint.get(35723) || 4352; case 32938: return core.sampleCoverage[0]; case 32939: return core.sampleCoverage[1]; case 3074: return core.read ? core.read.readBuffer : core.readBuffer;
    }
    if (CAPS[name]) return core.state[CAPS[name]]; if (name >= 34853 && name < 34861) return (core.draw ? core.draw.drawBuffers : core.drawBuffers)[name - 34853] || 0; core.fail(1280); return null;
  };
  // Uniforms
  const setUniform = (core, l, values, n, kinds, transpose = null) => {
    if (l === null || l === undefined) return; const u = inside(l); if (!u || !core.program || u.linked !== core.program.linked) { core.fail(1282, 'uniform: the location is of another program'); return; }
    const t = u.uniform.type, U = u.linked.U, size = t.n; if (size !== n || !kinds.includes(t.base)) { core.fail(1282, `uniform: '${u.uniform.name}' is a ${t.name}`); return; }
    const count = Math.min(Math.floor(values.length / n), u.left); if (!count || values.length % n) { core.fail(1281, 'uniform: wrong size'); return; } if (count > 1 && !u.uniform.array) { core.fail(1282); return; }
    for (let i = 0; i < count; i++) for (let c = 0; c < n; c++) { let v = Number(transpose ? values[i * n + (c % t.r) * t.c + Math.floor(c / t.r)] : values[i * n + c]) || 0; if (t.base === 'b') v = +(v !== 0); else if (t.base === 'i' || t.base === 's') v |= 0; else if (t.base === 'u') v >>>= 0; else v = Math.fround(v); if (t.base === 's' && (v < 0 || v >= UNITS)) { core.fail(1281); return; } U[u.slot + i * size + c] = v; }
  };
  const part = (v, from = 0, length = 0) => from || length ? Array.prototype.slice.call(v, from, length ? from + length : undefined) : v;
  for (let n = 1; n <= 4; n++) for (const [suffix, kinds] of [['f', 'fb'], ['i', 'ibs'], ['ui', 'ub']]) { methods[`uniform${n}${suffix}`] = function (l, ...v) { setUniform(this, l, v.slice(0, n), n, kinds); }; methods[`uniform${n}${suffix}v`] = function (l, v, from, length) { if (typeof v !== 'object' || v === null) throw new TypeError('uniform: a list is needed'); setUniform(this, l, part(v, from, length), n, kinds); }; }
  for (const name of ['2', '3', '4', '2x3', '2x4', '3x2', '3x4', '4x2', '4x3']) { const t = T['mat' + name]; methods[`uniformMatrix${name}fv`] = function (l, transpose, v, from, length) { if (transpose && !this.two) { this.fail(1281, 'uniformMatrix: cannot transpose'); return; } if (typeof v !== 'object' || v === null) throw new TypeError('uniformMatrix: a list is needed'); const u = inside(l); if (u && u.uniform.type !== t) { this.fail(1282, `uniform: '${u.uniform.name}' is a ${u.uniform.type.name}`); return; } setUniform(this, l, part(v, from, length), t.n, 'f', transpose || null); }; }

  // ---- Extensions ----
  const shared = {
    EXT_texture_filter_anisotropic: () => ({ TEXTURE_MAX_ANISOTROPY_EXT: 34046, MAX_TEXTURE_MAX_ANISOTROPY_EXT: 34047 }), OES_texture_float_linear: () => ({}), WEBGL_debug_renderer_info: () => ({ UNMASKED_VENDOR_WEBGL: 37445, UNMASKED_RENDERER_WEBGL: 37446 }), EXT_color_buffer_half_float: () => ({ RGBA16F_EXT: 34842, RGB16F_EXT: 34843, FRAMEBUFFER_ATTACHMENT_COMPONENT_TYPE_EXT: 33297, UNSIGNED_NORMALIZED_EXT: 35863 }), EXT_float_blend: () => ({}), KHR_parallel_shader_compile: () => ({ COMPLETION_STATUS_KHR: 37297 }),
    WEBGL_lose_context: (core) => ({ loseContext() { if (core.lost) return; core.lost = true; platform.later(() => core.canvas.dispatchEvent(new WebGLContextEvent('webglcontextlost', { cancelable: true }))); }, restoreContext() { if (!core.lost) return; platform.later(() => { core.lost = false; core.resize(); core.canvas.dispatchEvent(new WebGLContextEvent('webglcontextrestored')); }); } }),
  };
  const EXTENSIONS2 = { ...shared, EXT_color_buffer_float: () => ({}), OES_texture_half_float_linear: () => ({}) };
  const EXTENSIONS1 = {
    ...shared, OES_standard_derivatives: () => ({ FRAGMENT_SHADER_DERIVATIVE_HINT_OES: 35723 }), OES_element_index_uint: () => ({}), OES_texture_float: () => ({}), OES_texture_half_float: () => ({ HALF_FLOAT_OES: 36193 }), OES_texture_half_float_linear: () => ({}), WEBGL_color_buffer_float: () => ({ RGBA32F_EXT: 34836, RGB32F_EXT: 34837, FRAMEBUFFER_ATTACHMENT_COMPONENT_TYPE_EXT: 33297, UNSIGNED_NORMALIZED_EXT: 35863 }), EXT_shader_texture_lod: () => ({}), EXT_frag_depth: () => ({}), WEBGL_depth_texture: () => ({ UNSIGNED_INT_24_8_WEBGL: 34042 }), EXT_blend_minmax: () => ({ MIN_EXT: 32775, MAX_EXT: 32776 }), EXT_sRGB: () => ({ SRGB_EXT: 35904, SRGB_ALPHA_EXT: 35906, SRGB8_ALPHA8_EXT: 35907, FRAMEBUFFER_ATTACHMENT_COLOR_ENCODING_EXT: 33296 }),
    OES_vertex_array_object: (core) => ({ VERTEX_ARRAY_BINDING_OES: 34229, createVertexArrayOES: () => methods.createVertexArray.call(core), deleteVertexArrayOES: (o) => methods.deleteVertexArray.call(core, o), isVertexArrayOES: (o) => methods.isVertexArray.call(core, o), bindVertexArrayOES: (o) => methods.bindVertexArray.call(core, o) }),
    ANGLE_instanced_arrays: (core) => ({ VERTEX_ATTRIB_ARRAY_DIVISOR_ANGLE: 35070, drawArraysInstancedANGLE: (m, f, c, n) => core.drawArrays(m, f | 0, c | 0, n | 0, 'drawArraysInstanced'), drawElementsInstancedANGLE: (m, c, t, o, n) => core.drawElements(m, c | 0, t, o, n | 0, 'drawElementsInstanced'), vertexAttribDivisorANGLE: (i, d) => methods.vertexAttribDivisor.call(core, i, d) }),
    WEBGL_draw_buffers: (core) => { const out = { MAX_DRAW_BUFFERS_WEBGL: 34852, MAX_COLOR_ATTACHMENTS_WEBGL: 36063, drawBuffersWEBGL: (l) => methods.drawBuffers.call(core, l) }; for (let i = 0; i < 16; i++) { out[`COLOR_ATTACHMENT${i}_WEBGL`] = 36064 + i; out[`DRAW_BUFFER${i}_WEBGL`] = 34853 + i; } return out; },
  };
  const ONLY2 = new Set('copyBufferSubData getBufferSubData bindBufferBase bindBufferRange getIndexedParameter vertexAttribIPointer vertexAttribDivisor createVertexArray bindVertexArray deleteVertexArray isVertexArray vertexAttribI4i vertexAttribI4ui vertexAttribI4iv vertexAttribI4uiv getFragDataLocation getUniformBlockIndex uniformBlockBinding getActiveUniformBlockName getActiveUniformBlockParameter getUniformIndices getActiveUniforms texImage3D texSubImage3D texStorage2D texStorage3D copyTexSubImage3D compressedTexImage3D compressedTexSubImage3D createSampler deleteSampler isSampler bindSampler samplerParameteri samplerParameterf getSamplerParameter framebufferTextureLayer renderbufferStorageMultisample getInternalformatParameter drawBuffers readBuffer invalidateFramebuffer invalidateSubFramebuffer clearBufferfv clearBufferiv clearBufferuiv clearBufferfi blitFramebuffer drawArraysInstanced drawElementsInstanced drawRangeElements createQuery deleteQuery isQuery beginQuery endQuery getQuery getQueryParameter fenceSync isSync deleteSync clientWaitSync waitSync getSyncParameter createTransformFeedback deleteTransformFeedback isTransformFeedback bindTransformFeedback beginTransformFeedback endTransformFeedback pauseTransformFeedback resumeTransformFeedback transformFeedbackVaryings getTransformFeedbackVarying'.split(' '));
  for (const name of Object.keys(methods)) if (/^uniform(\dui|Matrix\dx)/.test(name)) ONLY2.add(name);

  // Which arguments are objects: a name that ends in ? may be null.
  const HANDLES = {}; const handles = (text) => { for (const line of text.trim().split('\n')) { const [names, types] = line.trim().split(':'); for (const name of names.trim().split(/\s+/)) HANDLES[name] = types.trim().split(/\s+/).map((t) => { const [at, type] = t.split('='); return { at: +at, optional: type.endsWith('?'), Type: ALL_TYPES['WebGL' + type.replace('?', '')] }; }); } };
  const ALL_TYPES = { WebGLBuffer, WebGLTexture, WebGLProgram, WebGLShader, WebGLFramebuffer, WebGLRenderbuffer, WebGLVertexArrayObject, WebGLUniformLocation, WebGLSampler, WebGLQuery, WebGLSync, WebGLTransformFeedback };
  handles(`attachShader detachShader: 0=Program 1=Shader
    bindAttribLocation getAttachedShaders getActiveAttrib getActiveUniform getAttribLocation getUniformLocation getProgramInfoLog getProgramParameter linkProgram validateProgram getFragDataLocation getUniformBlockIndex uniformBlockBinding getActiveUniformBlockName getActiveUniformBlockParameter getUniformIndices getActiveUniforms transformFeedbackVaryings getTransformFeedbackVarying: 0=Program
    compileShader shaderSource getShaderSource getShaderInfoLog getShaderParameter: 0=Shader
    getUniform: 0=Program 1=UniformLocation
    useProgram deleteProgram: 0=Program?
    deleteShader: 0=Shader?
    deleteBuffer: 0=Buffer?
    deleteTexture: 0=Texture?
    deleteFramebuffer: 0=Framebuffer?
    deleteRenderbuffer: 0=Renderbuffer?
    deleteVertexArray bindVertexArray: 0=VertexArrayObject?
    deleteSampler: 0=Sampler?
    deleteQuery: 0=Query?
    deleteSync: 0=Sync?
    bindBuffer: 1=Buffer?
    bindBufferBase bindBufferRange: 2=Buffer?
    bindTexture: 1=Texture?
    bindFramebuffer: 1=Framebuffer?
    bindRenderbuffer: 1=Renderbuffer?
    bindSampler: 1=Sampler?
    bindTransformFeedback: 1=TransformFeedback?
    samplerParameteri samplerParameterf getSamplerParameter: 0=Sampler
    beginQuery: 1=Query
    getQueryParameter: 0=Query
    clientWaitSync waitSync getSyncParameter: 0=Sync
    framebufferTexture2D: 3=Texture?
    framebufferTextureLayer: 2=Texture?
    framebufferRenderbuffer: 3=Renderbuffer?`);
  for (const name of Object.keys(methods)) if (/^uniform(\d|Matrix)/.test(name)) HANDLES[name] = [{ at: 0, optional: true, Type: WebGLUniformLocation }];
  const check = (core, name, takes, args) => {
    for (const { at, optional, Type } of takes) {
      const o = args[at]; if (o === null || o === undefined) { if (optional) continue; throw new TypeError(`${name}: argument ${at + 1} is not a ${Type.name}`); }
      if (!(o instanceof Type)) throw new TypeError(`${name}: argument ${at + 1} is not a ${Type.name}`);
      const state = o[SELF]; if (state.context !== core) { core.fail(1282, `${name}: the object is of another context`); return false; }
      if (state.deleted && (Type === WebGLProgram || Type === WebGLShader) && !name.startsWith('delete') && state.gone !== false) { if (Type === WebGLShader ? !state.users : core.program !== state) { core.fail(1281, `${name}: the object was deleted`); return false; } }
    }
    return true;
  };

  // The core has fields and helpers with the names of some calls, so calls go through a separate object.
  const context = (Type, constants, two) => {
    Object.defineProperty(Type.prototype, Symbol.toStringTag, { value: Type.name, configurable: true });
    for (const name of Object.keys(methods)) { if (!two && ONLY2.has(name)) continue; const f = methods[name], takes = HANDLES[name], gives = /^(get|is|create|check|fence|client|make)/.test(name), failed = /^is/.test(name) ? false : name === 'getAttribLocation' ? -1 : /^get/.test(name) ? null : undefined; Object.defineProperty(Type.prototype, name, { configurable: true, enumerable: true, writable: true, value: { [name](...args) { const core = this[SELF]; if (core.lost && !FINE.has(name)) return failed; if (takes && !check(core, name, takes, args)) return failed; const result = f.apply(core, args); return gives ? result : undefined; } }[name] }); }
    for (const name of Object.keys(constants)) for (const o of [Type, Type.prototype]) Object.defineProperty(o, name, { value: constants[name], enumerable: true });
    Object.defineProperties(Type.prototype, { canvas: { configurable: true, enumerable: true, get() { return this[SELF].shown; } }, drawingBufferWidth: { configurable: true, enumerable: true, get() { return this[SELF].screen.w; } }, drawingBufferHeight: { configurable: true, enumerable: true, get() { return this[SELF].screen.h; } }, drawingBufferColorSpace: { configurable: true, enumerable: true, get() { return 'srgb'; }, set(_) { } }, unpackColorSpace: { configurable: true, enumerable: true, get() { return 'srgb'; }, set(_) { } } });
  };
  class WebGLRenderingContext { constructor() { throw new TypeError('Illegal constructor'); } }
  class WebGL2RenderingContext { constructor() { throw new TypeError('Illegal constructor'); } }
  context(WebGLRenderingContext, C1, false); context(WebGL2RenderingContext, { ...C1, ...C2 }, true);
  // Fields set by calls of the same name: the calls above reach the core's own methods through this.
  const create = (canvas, shown, attributes, two) => { const core = new Core(canvas, attributes, two); if (core.lost) return null; core.shown = shown; const o = Object.create((two ? WebGL2RenderingContext : WebGLRenderingContext).prototype); Object.defineProperty(o, SELF, { value: core }); return { context: o, core }; };
  return { create, classes: { WebGLRenderingContext, WebGL2RenderingContext, WebGLBuffer, WebGLTexture, WebGLProgram, WebGLShader, WebGLFramebuffer, WebGLRenderbuffer, WebGLVertexArrayObject, WebGLUniformLocation, WebGLSampler, WebGLQuery, WebGLSync, WebGLTransformFeedback, WebGLActiveInfo, WebGLShaderPrecisionFormat, WebGLContextEvent } };
})
