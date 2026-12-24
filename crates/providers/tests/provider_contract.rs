use async_trait::async_trait;
use dockdrive_providers::{
    ByteRange, Checksum, Entry, ProviderCapabilities, ProviderError, ReadStream, RemotePath,
    StorageProvider, WriteStream,
};

struct ContractProvider;

#[async_trait]
impl StorageProvider for ContractProvider {
    fn capabilities(&self) -> ProviderCapabilities {
        ProviderCapabilities::default()
    }

    async fn list(&self, _: &RemotePath) -> Result<Vec<Entry>, ProviderError> {
        Ok(Vec::new())
    }

    async fn stat(&self, _: &RemotePath) -> Result<Entry, ProviderError> {
        Err(ProviderError::NotFound)
    }

    async fn read(&self, _: &RemotePath) -> Result<ReadStream, ProviderError> {
        Err(ProviderError::NotFound)
    }

    async fn read_range(&self, _: &RemotePath, _: ByteRange) -> Result<ReadStream, ProviderError> {
        Err(ProviderError::NotFound)
    }

    async fn write(&self, _: &RemotePath, _: WriteStream) -> Result<Entry, ProviderError> {
        Err(ProviderError::NotFound)
    }

    async fn create_dir(&self, _: &RemotePath) -> Result<(), ProviderError> {
        Err(ProviderError::NotFound)
    }

    async fn delete(&self, _: &RemotePath) -> Result<(), ProviderError> {
        Err(ProviderError::NotFound)
    }

    async fn rename(&self, _: &RemotePath, _: &RemotePath) -> Result<(), ProviderError> {
        Err(ProviderError::NotFound)
    }
}

#[tokio::test]
async fn checksum_method_is_backward_compatible_with_default_none() {
    let provider = ContractProvider;
    let checksum: Result<Option<Checksum>, ProviderError> =
        provider.checksum(&RemotePath::root()).await;
    assert_eq!(checksum, Ok(None));
    let capabilities = provider.capabilities();
    assert!(!capabilities.range_reads);
    assert!(!capabilities.atomic_rename);
    assert!(!capabilities.server_side_copy);
    assert!(!capabilities.checksums);
}
