// The inverse discrete Fourier transform of 256 complex numbers, three at a time, in two steps
// of 16 with one exchange through group memory between them:
//
//   X[k] = sum over n of x[n] e^(+2 pi i n k / 256),  n = 16 n1 + n0,  k = 16 k1 + k0
//        = sum over n0 of e^(2 pi i n0 k1 / 16) * w^(n0 k0) * (sum over n1 of x[n] e^(2 pi i n1 k0 / 16))
//
// Thread n0 of 16 sums over n1 and turns its sums by the powers of w = e^(2 pi i n0 / 256);
// after the exchange thread k0 sums over n0. The console does it in eight steps of 2 with 256
// threads and an exchange between each two.
#ifndef LARP_FOURIER_16X16_INCLUDED
#define LARP_FOURIER_16X16_INCLUDED

// Three complex numbers.
struct Complex3
{
    float3 re;
    float3 im;
};

Complex3 plus(Complex3 a, Complex3 b)
{
    Complex3 r = { a.re + b.re, a.im + b.im };
    return r;
}

Complex3 minus(Complex3 a, Complex3 b)
{
    Complex3 r = { a.re - b.re, a.im - b.im };
    return r;
}

// a turned a quarter: i a.
Complex3 quarter(Complex3 a)
{
    Complex3 r = { -a.im, a.re };
    return r;
}

// a turned by the unit number w (cosine, sine).
Complex3 turned(Complex3 a, float2 w)
{
    Complex3 r = { a.re * w.x - a.im * w.y, a.re * w.y + a.im * w.x };
    return r;
}

float2 times(float2 a, float2 b)
{
    return float2(a.x * b.x - a.y * b.y, a.x * b.y + a.y * b.x);
}

// The transform of 4.
void transform_4(inout Complex3 a, inout Complex3 b, inout Complex3 c, inout Complex3 d)
{
    const Complex3 even_sum = plus(a, c), even_difference = minus(a, c);
    const Complex3 odd_sum = plus(b, d), odd_difference = quarter(minus(b, d));
    a = plus(even_sum, odd_sum);
    b = plus(even_difference, odd_difference);
    c = minus(even_sum, odd_sum);
    d = minus(even_difference, odd_difference);
}

// e^(2 pi i m / 16), m = 0 .. 9: the turns of the transform of 16.
static const float2 SIXTEENTHS[10] = {
    float2(1.0, 0.0),
    float2(0.92387953251128674, 0.38268343236508977),
    float2(0.70710678118654752, 0.70710678118654752),
    float2(0.38268343236508977, 0.92387953251128674),
    float2(0.0, 1.0),
    float2(-0.38268343236508977, 0.92387953251128674),
    float2(-0.70710678118654752, 0.70710678118654752),
    float2(-0.92387953251128674, 0.38268343236508977),
    float2(-1.0, 0.0),
    float2(-0.92387953251128674, -0.38268343236508977),
};

// The transform of 16, in place and in order.
void transform_16(inout Complex3 x[16])
{
    [unroll] for (uint j = 0; j < 4; j++)
    {
        transform_4(x[j], x[j + 4], x[j + 8], x[j + 12]);
        [unroll] for (uint m = 1; m < 4; m++)
        {
            x[j + 4 * m] = turned(x[j + 4 * m], SIXTEENTHS[j * m]);
        }
    }
    Complex3 y[16];
    [unroll] for (uint l = 0; l < 4; l++)
    {
        Complex3 a = x[4 * l], b = x[4 * l + 1], c = x[4 * l + 2], d = x[4 * l + 3];
        transform_4(a, b, c, d);
        y[l] = a;
        y[l + 4] = b;
        y[l + 8] = c;
        y[l + 12] = d;
    }
    x = y;
}

// e^(2 pi i n m / 256) for m = 1, 2, 4, 8 and n = 0 .. 15: a power of thread n's turn is a
// product of at most four of its row's, each as exact as a float is.
static const float2 STEPS[4][16] = {
    { float2(1.0, 0.0), float2(0.9996988186962042, 0.024541228522912288),
      float2(0.9987954562051724, 0.049067674327418015), float2(0.9972904566786902, 0.07356456359966743),
      float2(0.9951847266721969, 0.0980171403295606), float2(0.99247953459871, 0.1224106751992162),
      float2(0.989176509964781, 0.14673047445536175), float2(0.9852776423889412, 0.17096188876030122),
      float2(0.9807852804032304, 0.19509032201612825), float2(0.9757021300385286, 0.2191012401568698),
      float2(0.970031253194544, 0.24298017990326387), float2(0.9637760657954398, 0.26671275747489837),
      float2(0.9569403357322088, 0.29028467725446233), float2(0.9495281805930367, 0.3136817403988915),
      float2(0.9415440651830208, 0.33688985339222005), float2(0.932992798834739, 0.3598950365349881) },
    { float2(1.0, 0.0), float2(0.9987954562051724, 0.049067674327418015),
      float2(0.9951847266721969, 0.0980171403295606), float2(0.989176509964781, 0.14673047445536175),
      float2(0.9807852804032304, 0.19509032201612825), float2(0.970031253194544, 0.24298017990326387),
      float2(0.9569403357322088, 0.29028467725446233), float2(0.9415440651830208, 0.33688985339222005),
      float2(0.9238795325112867, 0.3826834323650898), float2(0.9039892931234433, 0.4275550934302821),
      float2(0.881921264348355, 0.47139673682599764), float2(0.8577286100002721, 0.5141027441932217),
      float2(0.8314696123025452, 0.5555702330196022), float2(0.8032075314806449, 0.5956993044924334),
      float2(0.773010453362737, 0.6343932841636455), float2(0.7409511253549592, 0.6715589548470183) },
    { float2(1.0, 0.0), float2(0.9951847266721969, 0.0980171403295606),
      float2(0.9807852804032304, 0.19509032201612825), float2(0.9569403357322088, 0.29028467725446233),
      float2(0.9238795325112867, 0.3826834323650898), float2(0.881921264348355, 0.47139673682599764),
      float2(0.8314696123025452, 0.5555702330196022), float2(0.773010453362737, 0.6343932841636455),
      float2(0.7071067811865476, 0.7071067811865476), float2(0.6343932841636455, 0.7730104533627369),
      float2(0.5555702330196023, 0.8314696123025452), float2(0.4713967368259978, 0.8819212643483549),
      float2(0.38268343236508984, 0.9238795325112867), float2(0.29028467725446233, 0.9569403357322089),
      float2(0.19509032201612833, 0.9807852804032304), float2(0.09801714032956077, 0.9951847266721968) },
    { float2(1.0, 0.0), float2(0.9807852804032304, 0.19509032201612825),
      float2(0.9238795325112867, 0.3826834323650898), float2(0.8314696123025452, 0.5555702330196022),
      float2(0.7071067811865476, 0.7071067811865476), float2(0.5555702330196023, 0.8314696123025452),
      float2(0.38268343236508984, 0.9238795325112867), float2(0.19509032201612833, 0.9807852804032304),
      float2(0.0, 1.0), float2(-0.1950903220161282, 0.9807852804032304),
      float2(-0.3826834323650897, 0.9238795325112867), float2(-0.555570233019602, 0.8314696123025453),
      float2(-0.7071067811865475, 0.7071067811865476), float2(-0.8314696123025453, 0.5555702330196022),
      float2(-0.9238795325112867, 0.3826834323650899), float2(-0.9807852804032304, 0.1950903220161286) },
};

groupshared float3 exchanged_re[256];
groupshared float3 exchanged_im[256];

// Thread `thread` holds x[16 n1 + thread] in x[n1] and gets X[16 k1 + thread] in x[k1].
// Called by all 16 threads of a group.
void transform_256(uint thread, inout Complex3 x[16])
{
    transform_16(x);
    const float2 w = STEPS[0][thread];
    const float2 w2 = STEPS[1][thread];
    const float2 w4 = STEPS[2][thread];
    const float2 w8 = STEPS[3][thread];
    exchanged_re[thread * 16] = x[0].re;
    exchanged_im[thread * 16] = x[0].im;
    [unroll] for (uint k = 1; k < 16; k++)
    {
        float2 power = float2(1.0, 0.0);
        if (k & 1) { power = w; }
        if (k & 2) { power = (k & 1) ? times(power, w2) : w2; }
        if (k & 4) { power = (k & 3) ? times(power, w4) : w4; }
        if (k & 8) { power = (k & 7) ? times(power, w8) : w8; }
        const Complex3 sum = turned(x[k], power);
        exchanged_re[thread * 16 + k] = sum.re;
        exchanged_im[thread * 16 + k] = sum.im;
    }
    GroupMemoryBarrierWithGroupSync();
    [unroll] for (uint n = 0; n < 16; n++)
    {
        x[n].re = exchanged_re[n * 16 + thread];
        x[n].im = exchanged_im[n * 16 + thread];
    }
    transform_16(x);
}

#endif
