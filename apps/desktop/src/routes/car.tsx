import { createFileRoute, Outlet } from "@tanstack/react-router";
import { CarGate } from "@/components/car/CarGate";

export const Route = createFileRoute("/car")({
  component: CarLayout,
});

function CarLayout() {
  return (
    <CarGate>
      <Outlet />
    </CarGate>
  );
}
