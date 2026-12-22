pub mod corne;
#[cfg(not(feature = "xiao-ble"))]
mod nice_nano;
#[cfg(feature = "xiao-ble")]
mod xiao_ble;
