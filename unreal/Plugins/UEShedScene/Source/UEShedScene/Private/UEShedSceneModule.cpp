#include "Modules/ModuleManager.h"
#include "UEShedSceneOverrides.h"

class FUEShedSceneModule final : public IModuleInterface
{
	void StartupModule() override
	{
		FUEShedSceneOverrides::Startup();
	}
	void ShutdownModule() override
	{
		FUEShedSceneOverrides::Shutdown();
	}
};
IMPLEMENT_MODULE(FUEShedSceneModule, UEShedScene)
