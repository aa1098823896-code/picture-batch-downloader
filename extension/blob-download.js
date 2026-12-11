const channel = new BroadcastChannel("picture-downloader:blob");
channel.onmessage = ({data}) => {
    if (typeof data?.id === "string" && data.blob instanceof Blob) {
        channel.postMessage({id: data.id, url: URL.createObjectURL(data.blob)});
    }
};
