using UnrealBuildTool;

public class UEShedFixtureEditor : ModuleRules
{
	public UEShedFixtureEditor(ReadOnlyTargetRules Target) : base(Target)
	{
		PCHUsage = PCHUsageMode.UseExplicitOrSharedPCHs;

		PrivateDependencyModuleNames.AddRange(
			new string[]
			{
				"AnimationDataController",
				"AssetRegistry",
				"AssetTools",
				"BlueprintGraph",
				"Core",
				"CoreUObject",
				"DataLayerEditor",
				"Engine",
				"Landscape",
				"PhysicsCore",
				"GameplayTags",
				"EnhancedInput",
				"Foliage",
				"InputCore",
				"Json",
				"LevelSequence",
				"Localization",
				"MovieScene",
				"MovieSceneTracks",
				"Niagara",
				"Paper2D",
				"UniversalObjectLocator",
				"UEShedFixture",
				"UMG",
				"UMGEditor",
				"UnrealEd"
			}
		);
	}
}
