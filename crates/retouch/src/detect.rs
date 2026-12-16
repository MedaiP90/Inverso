//! Rule-based detection of dust, hairs and scratches in the density image.

mod background;
mod candidates;
mod density;
mod lines;
mod morph;
mod noise;
mod params;
mod plane;
mod spots;

#[cfg(test)]
mod test_support;
