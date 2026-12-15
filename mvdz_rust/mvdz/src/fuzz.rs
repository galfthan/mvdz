pub fn encode(demo: &[u8], max_threads: u8) -> crate::Result<Vec<u8>> {
    crate::encode::encode(demo, max_threads)
}

pub fn decode(file: &[u8], max_threads: u8) -> crate::Result<Vec<u8>> {
    crate::decode::decode(file, max_threads)
}
