import { assetReaderLayer, AssetReaderLive } from "@ue-shed/unreal-assets";
export { observeCliOperation } from "./cli-observe.js";

export function readerLayer(reader?: string) {
	return reader === undefined ? AssetReaderLive : assetReaderLayer({ executable: reader });
}
