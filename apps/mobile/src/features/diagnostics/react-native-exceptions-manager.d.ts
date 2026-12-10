// React Native exports no types for Libraries/* deep imports; the diagnostics recorder needs only this.
declare module "react-native/Libraries/Core/ExceptionsManager" {
  const ExceptionsManager: {
    handleException: (error: unknown, isFatal: boolean) => void;
  };
  export default ExceptionsManager;
}

